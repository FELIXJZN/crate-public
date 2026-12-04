//! Collab in the desktop app: talks to crate-server's /collab API on the public
//! address. The login token, the server address and which local project belongs to
//! which shared project are kept in collab.json in the app data folder.
//!
//! Sign-in: the app makes a random nonce, opens <server>/collab/login?nonce=… in the
//! browser (Google via Cloudflare Access), then asks /collab/api/claim until the
//! server hands over the token.

use crate::projects::Projects;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

type R<T> = Result<T, String>;

#[derive(Serialize, Deserialize, Clone)]
struct Saved {
    #[serde(default = "default_server")]
    server: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    /// local project file → shared project id
    #[serde(default)]
    links: BTreeMap<String, String>,
}
fn default_server() -> String {
    "https://crate.evrytkn.com".into()
}
impl Default for Saved {
    fn default() -> Self {
        Saved { server: default_server(), token: None, email: None, name: None, links: BTreeMap::new() }
    }
}

impl Collab {
    /// The app's HTTP client (for the audio cache's downloads of signed links).
    pub fn client(&self) -> &reqwest::Client {
        &self.http
    }
}

pub struct Collab {
    saved: Mutex<Saved>,
    file: PathBuf,
    http: reqwest::Client,
    plugins: Mutex<Option<HashSet<String>>>,
}

impl Collab {
    fn save(&self, s: &Saved) {
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&self.file, serde_json::to_vec_pretty(s).unwrap_or_default());
    }

    fn api(&self, path: &str) -> R<(String, String)> {
        let s = self.saved.lock().unwrap();
        let token = s.token.clone().ok_or("Sign in to collab first")?;
        Ok((format!("{}/collab/api{}", s.server.trim_end_matches('/'), path), token))
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> R<Value> {
        let res = req.send().await.map_err(|e| format!("Can't reach the collab server: {e}"))?;
        let status = res.status();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if status == reqwest::StatusCode::UNAUTHORIZED {
            let mut s = self.saved.lock().unwrap();
            s.token = None;
            self.save(&s);
            return Err("Your collab sign-in expired. Sign in again.".into());
        }
        if !status.is_success() || v["ok"] == false {
            return Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Collab server error {status}")));
        }
        Ok(v)
    }
}

pub fn init(app: &AppHandle) -> R<()> {
    let file = app.path().app_data_dir().map_err(|e| e.to_string())?.join("collab.json");
    let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    app.manage(Collab {
        saved: Mutex::new(saved),
        file,
        http: reqwest::Client::builder().timeout(Duration::from_secs(900)).build().map_err(|e| e.to_string())?,
        plugins: Mutex::new(None),
    });
    Ok(())
}

fn nonce() -> String {
    // 32 hex chars from the system's randomness (via a fresh UUID-like mix of time + address entropy)
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("random");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------------ status / sign-in

#[derive(Serialize)]
pub struct Status {
    signed_in: bool,
    email: Option<String>,
    name: Option<String>,
    server: String,
    links: BTreeMap<String, String>,
}

fn status_of(s: &Saved) -> Status {
    Status {
        signed_in: s.token.is_some(),
        email: s.email.clone(),
        name: s.name.clone(),
        server: s.server.clone(),
        links: s.links.clone(),
    }
}

#[tauri::command]
pub fn collab_status(c: State<Collab>) -> Status {
    status_of(&c.saved.lock().unwrap())
}

/// Opens the browser for Google sign-in; returns the nonce to poll with.
#[tauri::command]
pub fn collab_login_start(c: State<Collab>) -> R<String> {
    let n = nonce();
    let server = c.saved.lock().unwrap().server.clone();
    // the sign-in page offers Google and Discord
    let url = format!("{}/collab/signin?nonce={n}", server.trim_end_matches('/'));
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())?;
    Ok(n)
}

/// Asks the server whether the browser sign-in finished. Ok(None) = keep waiting.
#[tauri::command]
pub async fn collab_login_poll(c: State<'_, Collab>, nonce: String) -> R<Option<Status>> {
    let server = c.saved.lock().unwrap().server.clone();
    let res = c
        .http
        .get(format!("{}/collab/api/claim", server.trim_end_matches('/')))
        .query(&[("nonce", &nonce)])
        .send()
        .await
        .map_err(|e| format!("Can't reach the collab server: {e}"))?;
    let v: Value = res.json().await.unwrap_or(Value::Null);
    let Some(token) = v["token"].as_str() else { return Ok(None) };
    {
        let mut s = c.saved.lock().unwrap();
        s.token = Some(token.to_string());
    }
    let me = c.send(c.http.get(c.api("/me")?.0).bearer_auth(token)).await?;
    let mut s = c.saved.lock().unwrap();
    s.email = me["email"].as_str().map(String::from);
    s.name = me["name"].as_str().map(String::from);
    c.save(&s);
    Ok(Some(status_of(&s)))
}

#[tauri::command]
pub fn collab_logout(c: State<Collab>) {
    let mut s = c.saved.lock().unwrap();
    s.token = None;
    s.email = None;
    s.name = None;
    c.save(&s);
}

// ------------------------------------------------------------------ API pass-through

/// GET/POST/DELETE a JSON endpoint under /collab/api (path like "/me", "/projects/<id>").
#[tauri::command]
pub async fn collab_call(c: State<'_, Collab>, method: String, path: String, body: Option<Value>) -> R<Value> {
    if !path.starts_with('/') || path.contains("..") {
        return Err("bad path".into());
    }
    let (url, token) = c.api(&path)?;
    let req = match method.as_str() {
        "GET" => c.http.get(url),
        "POST" => c.http.post(url).json(&body.unwrap_or(Value::Null)),
        "PUT" => c.http.put(url).json(&body.unwrap_or(Value::Null)),
        "DELETE" => c.http.delete(url),
        _ => return Err("bad method".into()),
    };
    c.send(req.bearer_auth(token)).await
}

#[tauri::command]
pub fn collab_link(c: State<Collab>, local: String, project: Option<String>) {
    let mut s = c.saved.lock().unwrap();
    match project {
        Some(p) => s.links.insert(local, p),
        None => s.links.remove(&local),
    };
    c.save(&s);
}

// ------------------------------------------------------------------ files

/// Cloudflare refuses single requests over 100 MB, so files above 16 MB go up in
/// 8 MB pieces (PUT /uploads/{id}?offset=…), then the real call gets ?chunked={id}.
/// Pieces are paced to the server's rate_bps so the home line (and the site) stay usable.
const CHUNK: u64 = 8 * 1024 * 1024;

/// POST a file on disk to an upload endpoint, in pieces when it's big.
async fn upload_file(c: &Collab, endpoint: &str, query: &[(&str, &str)], path: &Path, mime: &str) -> R<Value> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let len = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?.len();
    let (url, token) = c.api(endpoint)?;
    if len <= 16 * 1024 * 1024 {
        let file = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file));
        return c
            .send(
                c.http
                    .post(url)
                    .query(query)
                    .bearer_auth(token)
                    .header("Content-Type", mime)
                    .header("Content-Length", len)
                    .timeout(Duration::from_secs(3600))
                    .body(body),
            )
            .await;
    }
    let mut idb = [0u8; 12];
    getrandom::fill(&mut idb).map_err(|e| e.to_string())?;
    let id: String = idb.iter().map(|b| format!("{b:02x}")).collect();
    let (purl, _) = c.api(&format!("/uploads/{id}"))?;
    let mut f = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
    let mut off = 0u64;
    let mut tries = 0;
    let mut rate: u64 = 2_000_000; // bytes/s until the server tells us
    while off < len {
        let t0 = std::time::Instant::now();
        let n = CHUNK.min(len - off) as usize;
        let mut buf = vec![0u8; n];
        f.seek(std::io::SeekFrom::Start(off)).await.map_err(|e| e.to_string())?;
        f.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
        let res = c
            .http
            .put(&purl)
            .query(&[("offset", off.to_string())])
            .bearer_auth(&token)
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(900))
            .body(buf)
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() || r.status() == reqwest::StatusCode::CONFLICT => {
                let ok = r.status().is_success();
                let v: Value = r.json().await.unwrap_or(Value::Null);
                match v["size"].as_u64() {
                    Some(sz) => off = sz,
                    None if ok => off += n as u64,
                    None => return Err("Upload got out of step".into()),
                }
                tries = 0;
                if let Some(r) = v["rate_bps"].as_u64() {
                    rate = r;
                }
                if ok && rate > 0 {
                    let share = Duration::from_secs_f64(n as f64 / rate as f64);
                    if let Some(wait) = share.checked_sub(t0.elapsed()) {
                        tokio::time::sleep(wait).await;
                    }
                }
            }
            Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => return Err("Your collab sign-in expired. Sign in again.".into()),
            Ok(r) if r.status().is_client_error() => {
                let v: Value = r.json().await.unwrap_or(Value::Null);
                return Err(v["error"].as_str().unwrap_or("Upload refused").to_string());
            }
            _ => {
                tries += 1;
                if tries > 4 {
                    return Err("Upload kept failing; check your connection and try again".into());
                }
                tokio::time::sleep(Duration::from_millis(1500 * tries)).await;
            }
        }
    }
    let mut q: Vec<(&str, &str)> = query.to_vec();
    q.push(("chunked", id.as_str()));
    c.send(c.http.post(url).query(&q).bearer_auth(token).timeout(Duration::from_secs(1800)).body(Vec::<u8>::new())).await
}

/// Upload version n of a local project to a shared project.
#[tauri::command]
pub async fn collab_push_version(
    app: AppHandle,
    c: State<'_, Collab>,
    project: String,
    local: String,
    n: u32,
    note: String,
) -> R<Value> {
    let bytes = app.state::<Projects>().store.lock().unwrap().read_version(&local, n)?;
    let file = Path::new(&local).file_name().and_then(|f| f.to_str()).unwrap_or("project.flp").to_string();
    let (url, token) = c.api(&format!("/projects/{project}/versions"))?;
    c.send(
        c.http
            .post(url)
            .query(&[("file", file.as_str()), ("note", note.as_str())])
            .bearer_auth(token)
            .header("Content-Type", "application/octet-stream")
            .body(bytes),
    )
    .await
}

// ------------------------------------------------------------------ project packages

/// Where a sample path from an .flp points on this PC. FL writes absolute paths, paths
/// relative to the project, or paths with %FLStudioUserData% / %FLStudioFactoryData%.
fn resolve_sample(raw: &str, project_dir: &Path) -> Option<PathBuf> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    let docs = Path::new(&home).join("Documents");
    let mut candidates: Vec<PathBuf> = vec![];
    let lower = raw.to_lowercase();
    if lower.starts_with("%flstudiouserdata%") {
        candidates.push(docs.join("Image-Line").join("FL Studio").join(raw["%FLStudioUserData%".len()..].trim_start_matches(['\\', '/'])));
    } else if lower.starts_with("%flstudiofactorydata%") {
        let rest = raw["%FLStudioFactoryData%".len()..].trim_start_matches(['\\', '/']).to_string();
        for base in [r"C:\Program Files\Image-Line", r"C:\Program Files (x86)\Image-Line"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    if e.file_name().to_string_lossy().to_lowercase().starts_with("fl studio") {
                        candidates.push(e.path().join(&rest));
                    }
                }
            }
        }
    } else {
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            candidates.push(p.clone());
        } else {
            candidates.push(project_dir.join(&p));
        }
        // moved since: look next to the project by file name
        if let Some(name) = p.file_name() {
            candidates.push(project_dir.join(name));
        }
    }
    candidates.into_iter().find(|c| c.is_file())
}

/// Build "<project> [vN].zip" in the temp folder: the .flp of version n plus every sample it
/// uses that exists on this PC, side by side like FL's own "zipped loop package", plus a
/// short readme listing anything that was missing. Returns (zip path, files, missing names).
fn build_package(flp_name: &str, flp: &[u8], project_dir: &Path, n: u32) -> R<(PathBuf, usize, Vec<String>)> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let info = crate_core::projects::parse_flp(flp);
    let samples = info.as_ref().map(|i| i.samples.clone()).unwrap_or_default();
    let stem = Path::new(flp_name).file_stem().and_then(|s| s.to_str()).unwrap_or("project");
    let out = std::env::temp_dir().join(format!("crate-package-{}-{}.zip", std::process::id(), n));
    let f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let deflate = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    // audio barely shrinks: store it, so packing is quick even for big sample sets
    let store = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
    z.start_file(flp_name, deflate).map_err(|e| e.to_string())?;
    z.write_all(flp).map_err(|e| e.to_string())?;
    let mut used: HashSet<String> = HashSet::from([flp_name.to_lowercase()]);
    let mut seen_src: HashSet<PathBuf> = HashSet::new();
    let (mut files, mut missing) = (1usize, vec![]);
    for raw in &samples {
        let Some(src) = resolve_sample(raw, project_dir) else {
            missing.push(raw.rsplit(['\\', '/']).next().unwrap_or(raw).to_string());
            continue;
        };
        if !seen_src.insert(src.clone()) {
            continue;
        }
        let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("sample.wav").to_string();
        // same file name from two folders: the second goes in a subfolder (FL searches those too)
        let mut entry = name.clone();
        let mut k = 2;
        while used.contains(&entry.to_lowercase()) {
            entry = format!("more {k}/{name}");
            k += 1;
        }
        used.insert(entry.to_lowercase());
        let mut input = std::fs::File::open(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        z.start_file(&entry, store).map_err(|e| e.to_string())?;
        std::io::copy(&mut input, &mut z).map_err(|e| e.to_string())?;
        files += 1;
    }
    let mut readme = format!(
        "{stem} — project package from Crate (v{n})\r\n\r\nUnzip this folder and open {flp_name}. The samples are next to it, so FL Studio finds them.\r\n{} sample file(s) included.\r\n",
        files - 1
    );
    if !missing.is_empty() {
        readme.push_str("\r\nNot on the sender's PC (FL Studio's own sounds are fine, you have those too):\r\n");
        for m in &missing {
            readme.push_str(&format!("  - {m}\r\n"));
        }
    }
    z.start_file("Crate package.txt", deflate).map_err(|e| e.to_string())?;
    z.write_all(readme.as_bytes()).map_err(|e| e.to_string())?;
    z.finish().map_err(|e| e.to_string())?;
    Ok((out, files, missing))
}

/// Upload version n of a local project as a package: the .flp plus all its samples, zipped.
#[tauri::command]
pub async fn collab_push_package(
    app: AppHandle,
    c: State<'_, Collab>,
    project: String,
    local: String,
    n: u32,
    note: String,
) -> R<Value> {
    let flp = app.state::<Projects>().store.lock().unwrap().read_version(&local, n)?;
    let flp_name = Path::new(&local).file_name().and_then(|f| f.to_str()).unwrap_or("project.flp").to_string();
    let dir = Path::new(&local).parent().map(Path::to_path_buf).unwrap_or_default();
    let name = flp_name.clone();
    let (zip_path, files, missing) = tauri::async_runtime::spawn_blocking(move || build_package(&name, &flp, &dir, n))
        .await
        .map_err(|e| e.to_string())??;
    let stem = Path::new(&flp_name).file_stem().and_then(|s| s.to_str()).unwrap_or("project");
    let zip_name = format!("{stem}.zip");
    let res = upload_file(
        &c,
        &format!("/projects/{project}/versions"),
        &[("file", zip_name.as_str()), ("note", note.as_str())],
        &zip_path,
        "application/zip",
    )
    .await;
    let _ = std::fs::remove_file(&zip_path);
    let mut v = res?;
    v["files"] = serde_json::json!(files);
    v["missing"] = serde_json::json!(missing);
    Ok(v)
}

/// Unpack a downloaded package into `<folder>/<name>/` and return the .flp inside (if any).
fn unpack_package(zip_path: &Path, folder: &Path) -> R<Option<PathBuf>> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    let stem = zip_path.file_stem().and_then(|s| s.to_str()).unwrap_or("package");
    let dest = free_path(folder, &safe_name(stem));
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    // extract() refuses names that would escape the folder (../, absolute paths)
    z.extract(&dest).map_err(|e| e.to_string())?;
    let flp = walkdir::WalkDir::new(&dest)
        .max_depth(3)
        .into_iter()
        .filter_map(|e| e.ok())
        .find(|e| e.file_type().is_file() && e.path().extension().map_or(false, |x| x.eq_ignore_ascii_case("flp")))
        .map(|e| e.into_path());
    Ok(flp)
}

fn safe_name(s: &str) -> String {
    s.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect::<String>().trim().to_string()
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.join(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), format!(".{b}")),
        None => (name.to_string(), String::new()),
    };
    let mut k = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({k}){ext}"));
        k += 1;
    }
    p
}

async fn download(c: &Collab, api_path: &str, dest: &Path) -> R<()> {
    let (url, token) = c.api(api_path)?;
    let res = c.http.get(url).bearer_auth(token).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Download failed ({})", res.status()));
    }
    let bytes = res.bytes().await.map_err(|e| e.to_string())?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(dest, &bytes).map_err(|e| e.to_string())
}

/// Download a shared version into `folder` as "<name> [v3 Alex].flp"; open it if asked.
#[tauri::command]
pub async fn collab_pull_version(
    c: State<'_, Collab>,
    project: String,
    n: u32,
    file_name: String,
    folder: String,
    open: bool,
) -> R<String> {
    let dest = free_path(Path::new(&folder), &safe_name(&file_name));
    download(&c, &format!("/projects/{project}/versions/{n}/file"), &dest).await?;
    let mut p = dest.to_string_lossy().to_string();
    // a package (.flp + samples): unpack it next to the download and open the .flp inside
    if dest.extension().map_or(false, |x| x.eq_ignore_ascii_case("zip")) {
        let (zp, f) = (dest.clone(), PathBuf::from(&folder));
        if let Ok(Ok(Some(flp))) = tauri::async_runtime::spawn_blocking(move || unpack_package(&zp, &f)).await {
            let _ = std::fs::remove_file(&dest);
            p = flp.to_string_lossy().to_string();
        }
    }
    if open {
        tauri_plugin_opener::open_path(&p, None::<&str>).map_err(|e| e.to_string())?;
    }
    Ok(p)
}

/// Download a stem into "<folder>/<project> stems/".
#[tauri::command]
pub async fn collab_pull_stem(
    c: State<'_, Collab>,
    project: String,
    request: String,
    hash: String,
    name: String,
    folder: String,
) -> R<String> {
    let dest = free_path(Path::new(&folder), &safe_name(&name));
    download(&c, &format!("/projects/{project}/requests/{request}/stems/{hash}"), &dest).await?;
    Ok(dest.to_string_lossy().to_string())
}

/// Upload stem files (paths on this PC) to a stem request.
#[tauri::command]
pub async fn collab_push_stems(c: State<'_, Collab>, project: String, request: String, files: Vec<String>) -> R<usize> {
    let mut n = 0;
    for f in files {
        let name = Path::new(&f).file_name().and_then(|x| x.to_str()).unwrap_or("stem.wav").to_string();
        upload_file(&c, &format!("/projects/{project}/requests/{request}/stems"), &[("name", name.as_str())], Path::new(&f), "application/octet-stream")
            .await
            .map_err(|e| format!("{name}: {e}"))?;
        n += 1;
    }
    Ok(n)
}

#[tauri::command]
pub async fn collab_pick_files(app: AppHandle) -> Vec<String> {
    use tauri_plugin_dialog::DialogExt;
    app.dialog()
        .file()
        .set_title("Pick the stems to send")
        .add_filter("Audio", &["wav", "flac", "aif", "aiff", "mp3", "ogg", "zip"])
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

// ------------------------------------------------------------------ installed plugins

/// Normalise plugin names so "Serum (x64)", "Serum.vst3" and "serum" match.
pub fn norm(name: &str) -> String {
    let mut s = name.to_lowercase();
    for cut in [".vst3", ".dll", ".clap", "(x64)", "(64 bit)", "x64", "vst3", "vst"] {
        s = s.replace(cut, "");
    }
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn scan_plugins(app: &AppHandle) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut roots: Vec<PathBuf> = vec![];
    // FL Studio's own plugin database: one file per installed plugin (Generators/Effects)
    if let Ok(docs) = app.path().document_dir() {
        roots.push(docs.join("Image-Line").join("FL Studio").join("Presets").join("Plugin database").join("Installed"));
        roots.push(docs.join("Image-Line").join("Data").join("FL Studio").join("Presets").join("Plugin database").join("Installed"));
    }
    for base in ["C:\\Program Files", "C:\\Program Files (x86)"] {
        let b = PathBuf::from(base);
        roots.push(b.join("Common Files").join("VST3"));
        roots.push(b.join("Common Files").join("CLAP"));
        roots.push(b.join("VSTPlugins"));
        roots.push(b.join("Steinberg").join("VSTPlugins"));
    }
    for r in roots.iter().filter(|r| r.is_dir()) {
        for e in walkdir::WalkDir::new(r).max_depth(6).into_iter().filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            let take = lower.ends_with(".fst")
                || lower.ends_with(".nfo")
                || lower.ends_with(".vst3")
                || lower.ends_with(".clap")
                || (lower.ends_with(".dll") && e.file_type().is_file());
            if take {
                let stem = name.rsplit_once('.').map(|(a, _)| a).unwrap_or(&name);
                found.insert(norm(stem));
            }
        }
    }
    found
}

/// Which of these plugin names are NOT installed on this PC.
/// FL's own plugins only count as missing when FL's plugin database was found.
#[tauri::command]
pub async fn collab_missing_plugins(app: AppHandle, names: Vec<String>, rescan: Option<bool>) -> R<Vec<String>> {
    let c = app.state::<Collab>();
    let need_scan = rescan.unwrap_or(false) || c.plugins.lock().unwrap().is_none();
    if need_scan {
        let a = app.clone();
        let set = tauri::async_runtime::spawn_blocking(move || scan_plugins(&a)).await.map_err(|e| e.to_string())?;
        *c.plugins.lock().unwrap() = Some(set);
    }
    let installed = c.plugins.lock().unwrap().clone().unwrap_or_default();
    if installed.is_empty() {
        return Ok(vec![]); // couldn't see any plugins: don't claim everything is missing
    }
    Ok(names.into_iter().filter(|n| !installed.contains(&norm(n))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flp_with_samples(samples: &[&str]) -> Vec<u8> {
        let mut ev = vec![];
        for smp in samples {
            let payload: Vec<u8> = smp.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
            ev.push(196u8);
            let mut len = payload.len();
            loop {
                let mut b = (len & 0x7f) as u8;
                len >>= 7;
                if len > 0 {
                    b |= 0x80;
                }
                ev.push(b);
                if len == 0 {
                    break;
                }
            }
            ev.extend(payload);
        }
        let mut f = b"FLhd".to_vec();
        f.extend(6u32.to_le_bytes());
        f.extend([0, 0, 4, 0, 96, 0]);
        f.extend(b"FLdt");
        f.extend((ev.len() as u32).to_le_bytes());
        f.extend(ev);
        f
    }

    #[test]
    fn package_has_flp_and_samples_and_unpacks() {
        let root = std::env::temp_dir().join(format!("crate-pkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let lib = root.join("lib");
        std::fs::create_dir_all(proj.join("audio")).unwrap();
        std::fs::create_dir_all(lib.join("other")).unwrap();
        std::fs::write(lib.join("kick.wav"), b"KICK").unwrap();
        std::fs::write(lib.join("other").join("kick.wav"), b"KICK2").unwrap();
        std::fs::write(proj.join("audio").join("vox.wav"), b"VOX").unwrap();
        let k1 = lib.join("kick.wav").to_string_lossy().to_string();
        let k2 = lib.join("other").join("kick.wav").to_string_lossy().to_string();
        let flp = flp_with_samples(&[&k1, &k2, "audio/vox.wav", "/gone/snare.wav", &k1]);
        let (zip_path, files, missing) = build_package("Song.flp", &flp, &proj, 3).unwrap();
        assert_eq!(files, 4, "flp + kick + other kick + vox (duplicate kick counted once)");
        assert_eq!(missing, vec!["snare.wav".to_string()]);
        let out = root.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let named = out.join("Song [v3 Amy].zip");
        std::fs::copy(&zip_path, &named).unwrap();
        let flp_path = unpack_package(&named, &out).unwrap().unwrap();
        let dir = flp_path.parent().unwrap();
        assert_eq!(std::fs::read(dir.join("kick.wav")).unwrap(), b"KICK");
        assert_eq!(std::fs::read(dir.join("more 2").join("kick.wav")).unwrap(), b"KICK2");
        assert_eq!(std::fs::read(dir.join("vox.wav")).unwrap(), b"VOX");
        assert!(dir.join("Crate package.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&zip_path);
    }

    #[test]
    fn plugin_names_match() {
        assert_eq!(norm("Serum (x64)"), norm("Serum"));
        assert_eq!(norm("Serum.vst3"), "serum");
        assert_eq!(norm("Fruity Limiter"), "fruitylimiter");
        assert_eq!(norm("Vital"), norm("vital.dll"));
    }
}

/// The Crate server this app talks to (for Rich Presence's Discord app id).
pub fn server_url(app: &AppHandle) -> String {
    app.try_state::<Collab>().map(|c| c.saved.lock().unwrap().server.clone()).unwrap_or_else(default_server)
}

// ------------------------------------------------------------------ renders, stems, cover

/// Waveform (hex, 2 chars per bar) and length, made by the app before uploading.
#[derive(serde::Deserialize)]
pub struct AudioMeta {
    pub path: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub peaks: String,
}

/// Put a render on a shared version (the bounce everyone can play).
#[tauri::command]
pub async fn collab_push_audio(c: State<'_, Collab>, project: String, n: u32, file: AudioMeta, name: Option<String>) -> R<Value> {
    let fname = name.unwrap_or_else(|| Path::new(&file.path).file_name().and_then(|x| x.to_str()).unwrap_or("bounce.wav").to_string());
    let d = file.duration.to_string();
    upload_file(&c, &format!("/projects/{project}/versions/{n}/audio"), &[("name", fname.as_str()), ("duration", d.as_str()), ("peaks", file.peaks.as_str())], Path::new(&file.path), "application/octet-stream").await
}

/// Upload exported stems to a shared version (same name again = replaced).
#[tauri::command]
pub async fn collab_push_version_stems(c: State<'_, Collab>, project: String, n: u32, files: Vec<AudioMeta>) -> R<usize> {
    let mut done = 0;
    for f in files {
        let name = Path::new(&f.path).file_name().and_then(|x| x.to_str()).unwrap_or("stem.wav").to_string();
        let d = f.duration.to_string();
        upload_file(&c, &format!("/projects/{project}/versions/{n}/stems"), &[("name", name.as_str()), ("duration", d.as_str()), ("peaks", f.peaks.as_str())], Path::new(&f.path), "application/octet-stream")
            .await
            .map_err(|e| format!("{name}: {e}"))?;
        done += 1;
    }
    Ok(done)
}

/// Set the release cover art of a shared project.
#[tauri::command]
pub async fn collab_set_cover(c: State<'_, Collab>, project: String, path: String) -> R<Value> {
    let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if len > 15 * 1024 * 1024 {
        return Err("That picture is over 15 MB".into());
    }
    upload_file(&c, &format!("/projects/{project}/cover"), &[], Path::new(&path), "application/octet-stream").await
}
