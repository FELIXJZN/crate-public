//! crate-server — runs on the homelab next to your project folders (an SMB share
//! mounted read-only), keeps a version history of every project file it sees,
//! and hosts Crate Collab, where versions are sent to collaborators.
//!
//! Config (environment variables):
//!   CRATE_PROJECTS         comma-separated project folders to watch (default: /projects;
//!                          CRATE_LIBRARY is still read if CRATE_PROJECTS isn't set).
//!                          "off" = collab-only server (e.g. a VPS): no
//!                          project folders, no history, just Crate Collab + updates.
//!   CRATE_DATA             where the history is stored             (default: /data)
//!   CRATE_PORT             HTTP port                               (default: 7878)
//!   CRATE_TOKEN            optional access token for /api          (default: none)
//!   CRATE_RESCAN_MINUTES   how often the folders are checked, 0 = off (default: 5)
//!   CRATE_WEB_DIR          folder with the web pages               (default: ./web)

mod collab;
mod loudness;
mod updates;

use axum::{
    body::Body,
    extract::{Query, Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use crate_core::projects::ProjectStore;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower_http::{
    compression::CompressionLayer,
    cors::{Any, CorsLayer},
    services::ServeDir,
};

/// The project history, shared with the collab module (which sends versions from it).
pub type Store = Arc<Mutex<ProjectStore>>;

struct Config {
    folders: Vec<String>,
    data_dir: PathBuf,
    port: u16,
    token: Option<String>,
    rescan_minutes: u64,
    web_dir: PathBuf,
}

impl Config {
    fn from_env() -> Config {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Config {
            folders: env("CRATE_PROJECTS")
                .or_else(|| env("CRATE_LIBRARY"))
                .unwrap_or_else(|| "/projects".into())
                .split(',')
                .filter(|s| !matches!(s.trim().to_lowercase().as_str(), "off" | "none"))
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            data_dir: PathBuf::from(env("CRATE_DATA").unwrap_or_else(|| "/data".into())),
            port: env("CRATE_PORT").and_then(|p| p.parse().ok()).unwrap_or(7878),
            token: env("CRATE_TOKEN"),
            rescan_minutes: env("CRATE_RESCAN_MINUTES").and_then(|p| p.parse().ok()).unwrap_or(5),
            web_dir: PathBuf::from(env("CRATE_WEB_DIR").unwrap_or_else(|| "./web".into())),
        }
    }
}

struct AppState {
    cfg: Config,
    store: Store,
    scanning: AtomicBool,
    last_scan: AtomicU64,
}
type Shared = Arc<AppState>;

fn log(msg: impl AsRef<str>) {
    println!("[crate-server] {}", msg.as_ref());
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Check the project folders for new saves. Only one scan runs at a time.
async fn run_scan(st: Shared, full: bool) {
    if st.scanning.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = std::time::Instant::now();
    let store = st.store.clone();
    let added = tokio::task::spawn_blocking(move || {
        let mut s = store.lock().unwrap();
        let added = if full { s.scan(|_| {}) } else { s.scan_changed() };
        if added > 0 {
            if let Err(e) = s.save() {
                log(format!("could not save history: {e}"));
            }
        }
        added
    })
    .await
    .unwrap_or(0);
    if added > 0 || full {
        log(format!("scan done: {added} new version(s) in {:.1}s", started.elapsed().as_secs_f32()));
    }
    st.last_scan.store(now(), Ordering::SeqCst);
    st.scanning.store(false, Ordering::SeqCst);
}

// ---------------------------------------------------------------- auth

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

async fn auth(State(st): State<Shared>, Query(q): Query<TokenQuery>, req: Request, next: Next) -> Response {
    let Some(expected) = st.cfg.token.as_deref() else {
        return next.run(req).await;
    };
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    // plain download links can't send headers, so ?token= is accepted too.
    if bearer == Some(expected) || q.token.as_deref() == Some(expected) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, Json(json!({ "error": "missing or wrong token" }))).into_response()
    }
}

// ---------------------------------------------------------------- handlers

async fn health(State(st): State<Shared>) -> Json<serde_json::Value> {
    Json(json!({
        "app": "crate-server",
        "version": env!("CARGO_PKG_VERSION"),
        "auth": st.cfg.token.is_some(),
        "collab_only": st.cfg.folders.is_empty(),
    }))
}

async fn status(State(st): State<Shared>) -> Json<serde_json::Value> {
    let s = st.store.lock().unwrap();
    let versions: usize = s.index.projects.values().map(|p| p.versions.len()).sum();
    Json(json!({
        "scanning": st.scanning.load(Ordering::SeqCst),
        "last_scan": st.last_scan.load(Ordering::SeqCst),
        "folders": s.index.folders,
        "projects": s.index.projects.len(),
        "versions": versions,
    }))
}

async fn projects(State(st): State<Shared>) -> Response {
    let store = st.store.clone();
    match tokio::task::spawn_blocking(move || store.lock().unwrap().view()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn rescan(State(st): State<Shared>) -> (StatusCode, Json<serde_json::Value>) {
    let already = st.scanning.load(Ordering::SeqCst);
    if !already {
        tokio::spawn(run_scan(st.clone(), true));
    }
    (StatusCode::ACCEPTED, Json(json!({ "scanning": true, "already": already })))
}

#[derive(Deserialize)]
struct VersionBody {
    path: String,
    n: u32,
    #[serde(default)]
    on: bool,
    #[serde(default)]
    note: String,
}

fn save_after(st: &Shared, f: impl FnOnce(&mut ProjectStore) -> Result<(), String>) -> Response {
    let mut s = st.store.lock().unwrap();
    match f(&mut s).and_then(|_| s.save()) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e }))).into_response(),
    }
}

async fn star(State(st): State<Shared>, Json(b): Json<VersionBody>) -> Response {
    save_after(&st, |s| s.set_starred(&b.path, b.n, b.on))
}

async fn note(State(st): State<Shared>, Json(b): Json<VersionBody>) -> Response {
    save_after(&st, |s| s.set_note(&b.path, b.n, &b.note))
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
    n: u32,
}

/// Download one stored version as "<name> [v<n>].<ext>".
async fn version_file(State(st): State<Shared>, Query(q): Query<FileQuery>) -> Response {
    let store = st.store.clone();
    let path = q.path.clone();
    let bytes = tokio::task::spawn_blocking(move || store.lock().unwrap().read_version(&path, q.n)).await;
    match bytes {
        Ok(Ok(b)) => {
            let p = Path::new(&q.path);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("project");
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("flp");
            let name: String = format!("{stem} [v{}].{ext}", q.n)
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || " ._-()[]".contains(c) { c } else { '_' })
                .collect();
            Response::builder()
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
                .body(Body::from(b))
                .unwrap()
        }
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[tokio::main]
async fn main() {
    let cfg = Config::from_env();
    let mut store = ProjectStore::open(cfg.data_dir.join("projects"));
    let fixed = store.reparse_broken();
    if fixed > 0 {
        let _ = store.save();
        log(format!("read {fixed} FL Studio 2026 versions again"));
    }
    // The configured folders are the source of truth on the server.
    store.index.folders = cfg.folders.clone();
    store.index.initialized = true;
    store.index.settings.background = false;

    let offsite = cfg.folders.is_empty();
    if offsite {
        log("collab-only mode (CRATE_PROJECTS=off): no project folders, no history scans");
    } else {
        log(format!("project folders: {}", cfg.folders.join(", ")));
    }
    log(format!("history: {}", store.dir.display()));
    log(format!("{} projects in saved history", store.index.projects.len()));
    for f in &cfg.folders {
        if !Path::new(f).is_dir() {
            log(format!("folder {f} is not available (share down?) — its history is kept"));
        }
    }
    if cfg.token.is_none() {
        log("no CRATE_TOKEN set — anyone who can reach this port can read the project history API");
    }

    let st: Shared = Arc::new(AppState {
        store: Arc::new(Mutex::new(store)),
        scanning: AtomicBool::new(false),
        last_scan: AtomicU64::new(0),
        cfg,
    });

    // Full scan at start, then quick checks (only changed files are read).
    if !offsite {
        tokio::spawn(run_scan(st.clone(), true));
    }
    if st.cfg.rescan_minutes > 0 && !offsite {
        let st2 = st.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(st2.cfg.rescan_minutes * 60));
            t.tick().await; // skip the immediate tick
            loop {
                t.tick().await;
                run_scan(st2.clone(), false).await;
            }
        });
    }

    let api = Router::new()
        .route("/projects", get(projects))
        .route("/projects/star", post(star))
        .route("/projects/note", post(note))
        .route("/projects/file", get(version_file))
        .route("/status", get(status))
        .route("/rescan", post(rescan))
        .layer(middleware::from_fn_with_state(st.clone(), auth))
        .route("/health", get(health));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION])
        .expose_headers([header::CONTENT_LENGTH, header::CONTENT_DISPOSITION]);

    let mut app = Router::new().nest("/api", api).route("/", get(|| async { Redirect::temporary("/collab/") }));
    // Collab (public through the Cloudflare Tunnel) only runs when CF_TEAM + CF_AUD are set.
    match collab::CollabConfig::from_env(&st.cfg.data_dir) {
        Some(cc) => {
            app = app.nest_service(
                "/collab",
                // offsite there's no share to send versions from
                collab::router(collab::Collab::new(cc, (!offsite).then(|| st.store.clone())), st.cfg.web_dir.clone()),
            )
        }
        None => log("collab off (set CF_TEAM and CF_AUD to switch it on)"),
    }
    // Desktop app updates (public through the tunnel, so collaborators get them too).
    match updates::Updates::from_env() {
        Some(u) => app = app.nest_service("/updates", updates::router(u)),
        None => log("app updates off (set GITHUB_TOKEN to switch them on)"),
    }
    let app = app
        .fallback_service(ServeDir::new(&st.cfg.web_dir))
        .layer(CompressionLayer::new())
        .layer(cors)
        .with_state(st.clone());

    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], st.cfg.port));
    log(format!("listening on http://{addr}"));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("cannot bind port");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .unwrap();
}
