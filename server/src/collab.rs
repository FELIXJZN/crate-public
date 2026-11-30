//! Crate collab: shared projects for collaborators, reachable on the public
//! address (e.g. crate.evrytkn.com/collab) through the Cloudflare Tunnel.
//!
//! Who may use it: people with an account in the user directory. Sign-in goes through
//! Cloudflare Access (Google); Crate then checks the optional outside user
//! directory (UPLINK_API_URL: active + accepted the privacy notice). Owners in
//! CRATE_OWNERS always get in.
//!
//! Sign-in flow:
//!   /collab/login           (behind Cloudflare Access) → Crate token
//!     ?nonce=…              desktop app: token waits for /collab/api/claim
//!     otherwise             web: token goes to localStorage, back to /collab/
//!   /collab/api/*           Bearer token (not behind Access, so the desktop app can call it)
//!
//! Data (CRATE_COLLAB_DIR): collab.json + blobs/<sha256> (project files and stems).

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use crate_core::projects::{parse_flp, FlpInfo};
use futures_util::StreamExt;
use hmac::{Hmac, Mac};
use rsa::{pkcs1v15::VerifyingKey, signature::Verifier, BigUint, RsaPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, RwLock};

const TOKEN_DAYS: u64 = 90;
const MAX_PROJECT_FILE: usize = 256 * 1024 * 1024;
/// A project package: the .flp plus its samples, zipped.
const MAX_PACKAGE: usize = 4 * 1024 * 1024 * 1024;
const MAX_STEM: usize = 2 * 1024 * 1024 * 1024;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
fn log(msg: impl AsRef<str>) {
    println!("[crate-collab] {}", msg.as_ref());
}
fn rand_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("random");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------------ config

pub struct CollabConfig {
    pub dir: PathBuf,
    /// CRATE_DEMO=1: the test server. A banner says so and Discord posts are switched off,
    /// so a copy of the real data never pings real channels.
    pub demo: bool,
    /// Big transfers (downloads, the player, and the pace the browser/app upload at) are
    /// held to this many bytes per second, so one big file doesn't choke the home line and
    /// the site stays usable. CRATE_TRANSFER_MBPS (megabit/s), default 16; 0 = no limit.
    pub transfer_bps: u64,
    /// Copies of recently played files on the server's own disk, so playback doesn't wait on the
    /// network storage (e.g. a Hetzner Storage Box). CRATE_CACHE_DIR (default: temp folder),
    /// CRATE_CACHE_GB (default 10; 0 = off).
    pub cache_dir: Option<PathBuf>,
    pub cache_bytes: u64,
    pub public_url: String,
    pub cf_team: String,
    pub cf_aud: String,
    pub owners: Vec<String>,
    pub allow: Vec<String>,
    pub uplink_url: Option<String>,
    pub uplink_token: Option<String>,
    /// Discord app (https://discord.com/developers): sign in with Discord + Rich Presence id.
    pub discord_id: Option<String>,
    pub discord_secret: Option<String>,
    /// Storage each person gets for projects they own (CRATE_QUOTA_GB); None = no limit.
    pub default_quota: Option<u64>,
    /// Offsite: the home crate-server whose project history owners can send from
    /// (CRATE_SHARE_URL, e.g. http://<home server ip>:7878, + CRATE_SHARE_TOKEN).
    pub share_url: Option<String>,
    pub share_token: Option<String>,
    secret: Vec<u8>,
}

impl CollabConfig {
    pub fn from_env(data_dir: &std::path::Path) -> Option<CollabConfig> {
        let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let list = |k: &str| {
            env(k)
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        let cf_team = env("CF_TEAM")?;
        let cf_aud = env("CF_AUD")?;
        let dir = PathBuf::from(env("CRATE_COLLAB_DIR").unwrap_or_else(|| data_dir.join("collab").to_string_lossy().into()));
        // Safety: when the big drive isn't mounted (after a crash, a dirty NTFS disk…) the
        // folder is an empty stub on the system disk, and uploads would fill the VM.
        // CRATE_COLLAB_MIN_DISK_GB=100 → refuse to run Collab on a disk smaller than that.
        if let Some(min_gb) = env("CRATE_COLLAB_MIN_DISK_GB").and_then(|v| v.parse::<f64>().ok()).filter(|g| *g > 0.0) {
            let probe = if dir.exists() { dir.clone() } else { dir.parent().map(PathBuf::from).unwrap_or_else(|| dir.clone()) };
            if let Some((total, _)) = disk_space(&probe) {
                if (total as f64) < min_gb * 1024.0 * 1024.0 * 1024.0 {
                    log(format!(
                        "collab off: {} is on a {:.0} GB disk, smaller than CRATE_COLLAB_MIN_DISK_GB={min_gb}. Is the data drive mounted?",
                        dir.display(),
                        total as f64 / 1073741824.0
                    ));
                    return None;
                }
            }
        }
        if let Err(e) = std::fs::create_dir_all(dir.join("blobs")) {
            log(format!("collab off: can't write to {} ({e}). The folder must be writable for uid 1000.", dir.display()));
            return None;
        }
        // Token signing key: from the env, or generated once and kept next to the data.
        let secret = match env("CRATE_SECRET") {
            Some(s) => s.into_bytes(),
            None => {
                let f = dir.join("secret");
                match std::fs::read_to_string(&f) {
                    Ok(s) if s.trim().len() >= 32 => s.trim().as_bytes().to_vec(),
                    _ => {
                        let s = rand_hex(32);
                        if let Err(e) = std::fs::write(&f, &s) {
                            log(format!("collab off: can't save {} ({e}). The folder must be writable for uid 1000.", f.display()));
                            return None;
                        }
                        s.into_bytes()
                    }
                }
            }
        };
        let demo = env("CRATE_DEMO").map(|v| v != "0" && v.to_lowercase() != "false").unwrap_or(false);
        if demo {
            log("DEMO server: Discord channel posts are off");
        }
        let transfer_bps = env("CRATE_TRANSFER_MBPS").and_then(|v| v.parse::<f64>().ok()).unwrap_or(16.0).max(0.0);
        let transfer_bps = (transfer_bps * 1_000_000.0 / 8.0) as u64;
        let cache_gb = env("CRATE_CACHE_GB").and_then(|v| v.parse::<f64>().ok()).unwrap_or(10.0).max(0.0);
        let cache_dir = if cache_gb > 0.0 {
            Some(env("CRATE_CACHE_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("crate-cache")))
        } else {
            None
        };
        Some(CollabConfig {
            dir,
            demo,
            transfer_bps,
            cache_dir,
            cache_bytes: (cache_gb * 1e9) as u64,
            public_url: env("CRATE_PUBLIC_URL").unwrap_or_else(|| "https://crate.evrytkn.com".into()),
            cf_team: cf_team.trim_end_matches(".cloudflareaccess.com").to_string(),
            cf_aud,
            owners: list("CRATE_OWNERS"),
            allow: list("CRATE_COLLAB_ALLOW"),
            uplink_url: env("UPLINK_API_URL").map(|u| u.trim_end_matches('/').to_string()),
            uplink_token: env("UPLINK_TOKEN"),
            discord_id: env("DISCORD_CLIENT_ID"),
            discord_secret: env("DISCORD_CLIENT_SECRET"),
            share_url: env("CRATE_SHARE_URL").map(|u| u.trim_end_matches('/').to_string()),
            share_token: env("CRATE_SHARE_TOKEN"),
            default_quota: env("CRATE_QUOTA_GB").and_then(|v| v.parse::<f64>().ok()).filter(|g| *g > 0.0).map(gb_to_bytes),
            secret,
        })
    }
}

// ------------------------------------------------------------------ data

#[derive(Serialize, Deserialize, Clone, Default)]
struct Data {
    #[serde(default)]
    projects: BTreeMap<String, Project>,
    /// email → profile
    #[serde(default)]
    people: BTreeMap<String, Person>,
    /// project id → Discord webhook URL (kept out of project JSON so members never see it)
    #[serde(default)]
    webhooks: BTreeMap<String, String>,
    /// email → access decided in the admin panel (on top of CRATE_OWNERS / the user directory)
    #[serde(default)]
    access: BTreeMap<String, Access>,
    /// email → that person's own contact book (people they want to invite or reach)
    #[serde(default)]
    contacts: BTreeMap<String, Vec<Contact>>,
    /// project id → salted password hash for its public link
    #[serde(default)]
    share_pw: BTreeMap<String, String>,
    /// project id → plays/downloads through its public link (newest last, capped)
    #[serde(default)]
    listens: BTreeMap<String, Vec<Listen>>,
}

/// Someone in your contact book: maybe not on Crate yet.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Contact {
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    added: u64,
}

/// One person in the admin panel: waiting, allowed or blocked, plus what they are to you.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Access {
    /// "pending" (tried to sign in), "allowed" or "blocked"
    status: String,
    /// friend / client / collaborator / team (free text, shown to owners)
    #[serde(default)]
    role: String,
    /// name we saw when they tried to sign in
    #[serde(default)]
    name: String,
    /// first time we saw them / last change
    #[serde(default)]
    at: u64,
    /// how they tried to get in: google / discord / invite
    #[serde(default)]
    via: String,
}

const ROLES: [&str; 5] = ["", "friend", "client", "collaborator", "team"];

#[derive(Serialize, Deserialize, Clone, Default)]
struct Person {
    name: String,
    /// Name the person chose to show ("DJ Name"); empty = the Google / user-directory name.
    #[serde(default)]
    display: String,
    /// @handle: unique, lower case, 3–20 of a-z 0-9 _ . — made on first sign-in, changeable.
    #[serde(default)]
    username: String,
    /// Blue check, given by an owner (owners always have one).
    #[serde(default)]
    verified: bool,
    /// Close friend: the diamond with the black middle, orange. (Field name kept from
    /// the old gold check so existing data keeps working.)
    #[serde(default)]
    gold: bool,
    /// VIP: the same diamond in yellow. Wins over close friend.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    vip: bool,
    /// Role badges, shown next to the diamond: a donator (sunglasses) …
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    donator: bool,
    /// … and a moderator (wrench). Owners always show the wrench.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    moderator: bool,
    /// Linked Discord account (id + @name), for "Sign in with Discord".
    #[serde(default)]
    discord_id: String,
    #[serde(default)]
    discord_name: String,
    /// The person chose not to show their blue check.
    #[serde(default)]
    hide_check: bool,
    /// Storage for projects this person owns, in MB, set in the admin panel.
    /// None = the server default (CRATE_QUOTA_GB); Some(0) = no limit.
    #[serde(default)]
    quota_mb: Option<u64>,
    /// Profile picture: "<sha256>.<png|jpg|webp>" in collab/avatars, empty = initials.
    #[serde(default)]
    avatar: String,
    #[serde(default)]
    first_seen: u64,
    #[serde(default)]
    last_seen: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Project {
    id: String,
    name: String,
    owner: String,
    members: Vec<String>,
    created: u64,
    #[serde(default)]
    versions: Vec<Version>,
    #[serde(default)]
    requests: Vec<StemRequest>,
    /// Public link (read-only, no sign-in): anyone with /collab/#/s/<share> can see the
    /// versions and listen to the bounces. None = not shared. The owner turns it on/off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    share: Option<String>,
    /// Release info (the "Release" tab): title, artists, date, label, codes, stores, video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<Release>,
    /// How the public link behaves: password, downloads, expiry, newest only.
    #[serde(default, skip_serializing_if = "ShareOpts::is_default")]
    share_opts: ShareOpts,
}

/// Everything about putting the track out. All free text; nothing is required.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Release {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: String,
    #[serde(default)]
    genre: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    bpm: String,
    /// YYYY-MM-DD; before today = upcoming, on/after = released.
    #[serde(default)]
    date: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    isrc: String,
    #[serde(default)]
    upc: String,
    #[serde(default)]
    mastered_by: String,
    /// The version whose bounce is the final master (None = newest with a bounce).
    #[serde(default)]
    master: Option<u32>,
    #[serde(default)]
    links: Vec<ReleaseLink>,
    #[serde(default)]
    video: String,
    #[serde(default)]
    video_note: String,
    #[serde(default)]
    credits: String,
    /// "in progress" | "mixing" | "mastered" | "released"
    #[serde(default)]
    status: String,
    /// Cover art: blob hash (set with PUT /projects/{id}/cover, not with the release form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct ReleaseLink {
    name: String,
    url: String,
}

impl Release {
    fn clean(mut self) -> Result<Self, &'static str> {
        let cut = |s: &mut String, n: usize| {
            *s = s.trim().chars().take(n).collect();
        };
        for f in [&mut self.title, &mut self.artists, &mut self.genre, &mut self.key, &mut self.bpm, &mut self.label, &mut self.isrc, &mut self.upc, &mut self.mastered_by, &mut self.video_note] {
            cut(f, 120);
        }
        cut(&mut self.date, 10);
        self.status = self.status.trim().to_lowercase();
        if !["", "in progress", "mixing", "mastered", "released"].contains(&self.status.as_str()) {
            return Err("Status must be in progress, mixing, mastered or released");
        }
        cut(&mut self.video, 400);
        cut(&mut self.credits, 2000);
        let link_ok = |u: &str| u.is_empty() || u.starts_with("https://") || u.starts_with("http://");
        if !link_ok(&self.video) {
            return Err("The video link has to start with https://");
        }
        self.links.truncate(12);
        for l in &mut self.links {
            cut(&mut l.name, 40);
            cut(&mut l.url, 400);
            if !link_ok(&l.url) {
                return Err("Store links have to start with https://");
            }
        }
        self.links.retain(|l| !l.name.is_empty() || !l.url.is_empty());
        if !self.date.is_empty() && !(self.date.len() == 10 && self.date.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() })) {
            return Err("Release date must look like 2026-12-24");
        }
        Ok(self)
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Version {
    n: u32,
    by: String,
    at: u64,
    file: String,
    size: u64,
    hash: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    flp: Option<FlpInfo>,
    /// Package (.zip with the .flp and its samples): how many files are in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package: Option<u32>,
    /// A bounce to listen to (mp3/wav/flac/…), so people can play the version in the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audio: Option<Audio>,
    /// Exported stems of this version (FL: Export → Split mixer tracks), played stacked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stems: Vec<Audio>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Audio {
    name: String,
    by: String,
    at: u64,
    size: u64,
    hash: String,
    /// seconds, measured by the browser that uploaded it
    #[serde(default)]
    duration: f64,
    /// waveform: up to 400 bars, 0–255, made by the browser that uploaded it
    #[serde(default)]
    peaks: Vec<u8>,
    /// integrated loudness (EBU R128, LUFS), measured by the server: for loudness-matched A/B
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lufs: Option<f32>,
}

/// Audio files the player and the upload accept, by extension → MIME type.
fn audio_mime(name: &str) -> Option<&'static str> {
    let ext = name.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "m4a" | "aac" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg",
        "aif" | "aiff" => "audio/aiff",
        _ => return None,
    })
}

const MAX_AUDIO: usize = 1024 * 1024 * 1024;
const MAX_COVER: usize = 15 * 1024 * 1024;
const MAX_VERSION_STEMS: usize = 64;

#[derive(Serialize, Deserialize, Clone)]
struct StemRequest {
    id: String,
    by: String,
    at: u64,
    /// Which version the stems should come from.
    version: u32,
    /// Channels to bounce (name + plugin).
    channels: Vec<RequestedChannel>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    stems: Vec<Stem>,
}

#[derive(Serialize, Deserialize, Clone)]
struct RequestedChannel {
    name: String,
    plugin: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Stem {
    name: String,
    by: String,
    at: u64,
    size: u64,
    hash: String,
}

pub struct Collab {
    cfg: CollabConfig,
    data: RwLock<Data>,
    /// nonce → (token, created) for the desktop app's sign-in
    pending: Mutex<HashMap<String, (String, u64)>>,
    /// "project#version" → last time it was posted to Discord (no spamming the channel)
    shared: Mutex<HashMap<String, u64>>,
    /// Cloudflare Access signing keys: kid → (n, e), fetched at
    keys: Mutex<(u64, HashMap<String, RsaPublicKey>)>,
    http: reqwest::Client,
    /// One shared lane for big transfers: when the lane is next free. All downloads and
    /// playback together stay under transfer_bps, so the site itself keeps answering.
    lane: Arc<std::sync::Mutex<std::time::Instant>>,
    /// Playback has its own lane, so pressing play never queues behind a download or stems.
    play_lane: Arc<std::sync::Mutex<std::time::Instant>>,
    /// files being copied into the local cache right now
    warming: std::sync::Mutex<std::collections::HashSet<String>>,
    /// loudness measurements: one at a time (decoding is CPU-heavy), each file once
    measuring: std::sync::Mutex<std::collections::HashSet<String>>,
    measure_lane: Arc<tokio::sync::Semaphore>,
    /// public link → (wrong-password tries, since when)
    unlock_tries: std::sync::Mutex<HashMap<String, (u32, u64)>>,
    /// The server's own project history (the share), so owners can send versions from it.
    store: Option<crate::Store>,
}
pub type SharedCollab = Arc<Collab>;

impl Collab {
    pub fn new(cfg: CollabConfig, store: Option<crate::Store>) -> SharedCollab {
        let mut data: Data = std::fs::read(cfg.dir.join("collab.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // versions an older Crate couldn't look inside (FL Studio 2026): read them again
        let mut fixed = 0;
        for p in data.projects.values_mut() {
            for v in p.versions.iter_mut() {
                if !v.flp.as_ref().map_or(false, crate_core::projects::needs_reparse) {
                    continue;
                }
                let path = cfg.dir.join("blobs").join(&v.hash);
                let f = if v.file.to_lowercase().ends_with(".zip") {
                    read_package(&path).ok().and_then(|(f, _)| f)
                } else {
                    std::fs::read(&path).ok().and_then(|b| parse_flp(&b))
                };
                if let Some(f) = f.filter(|f| !crate_core::projects::needs_reparse(f)) {
                    v.flp = Some(f);
                    fixed += 1;
                }
            }
        }
        if fixed > 0 {
            if let Ok(b) = serde_json::to_vec_pretty(&data) {
                let _ = std::fs::write(cfg.dir.join("collab.json"), b);
            }
            log(format!("read {fixed} FL Studio 2026 versions again"));
        }
        // people from before usernames existed get one now (saved with the next change)
        let missing: Vec<String> = data.people.iter().filter(|(_, p)| p.username.is_empty()).map(|(e, _)| e.clone()).collect();
        for e in missing {
            let u = make_username(&data, &e);
            if let Some(p) = data.people.get_mut(&e) {
                p.username = u;
            }
        }
        log(format!(
            "collab on: data in {}, Cloudflare team {}, user directory check {}",
            cfg.dir.display(),
            cfg.cf_team,
            if cfg.uplink_url.is_some() { "on" } else { "off (only CRATE_OWNERS / CRATE_COLLAB_ALLOW)" }
        ));
        let c = Arc::new(Collab {
            cfg,
            data: RwLock::new(data),
            pending: Mutex::new(HashMap::new()),
            shared: Mutex::new(HashMap::new()),
            keys: Mutex::new((0, HashMap::new())),
            lane: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
            play_lane: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
            warming: Default::default(),
            measuring: Default::default(),
            measure_lane: Arc::new(tokio::sync::Semaphore::new(1)),
            unlock_tries: Default::default(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(8)).build().unwrap(),
            store,
        });
        // measure older bounces' loudness after start-up (when there's a runtime to do it on)
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            let c2 = c.clone();
            h.spawn(async move {
                tokio::time::sleep(Duration::from_secs(30)).await;
                c2.measure_missing().await;
            });
        }
        c
    }

    async fn save(&self, d: &Data) -> Result<(), String> {
        let file = self.cfg.dir.join("collab.json");
        let tmp = self.cfg.dir.join("collab.json.tmp");
        let bytes = serde_json::to_vec_pretty(d).map_err(|e| e.to_string())?;
        tokio::fs::write(&tmp, bytes).await.map_err(|e| e.to_string())?;
        tokio::fs::rename(&tmp, &file).await.map_err(|e| e.to_string())
    }

    fn blob(&self, hash: &str) -> PathBuf {
        self.cfg.dir.join("blobs").join(hash)
    }

    // -------------------------------------------------------------- local play cache

    /// The local copy of a file, if there is one (and marks it as just used).
    fn cached(&self, hash: &str) -> Option<PathBuf> {
        let p = self.cfg.cache_dir.as_ref()?.join(hash);
        let f = std::fs::File::options().write(true).open(&p).ok()?;
        let _ = f.set_modified(std::time::SystemTime::now()); // least recently used goes first
        Some(p)
    }

    /// Copy a file from the storage to the local disk in the background (once at a time per file),
    /// then drop the least recently used copies until the cache fits.
    fn warm(self: &Arc<Self>, hash: &str) {
        let Some(dir) = self.cfg.cache_dir.clone() else { return };
        if dir.join(hash).exists() || !self.warming.lock().unwrap().insert(hash.to_string()) {
            return;
        }
        let (c, hash) = (self.clone(), hash.to_string());
        tokio::spawn(async move {
            let src = c.blob(&hash);
            let size = tokio::fs::metadata(&src).await.map(|m| m.len()).unwrap_or(0);
            let room = |dir: &std::path::Path| fs4::available_space(dir).map(|free| free > size + 2_000_000_000).unwrap_or(false);
            if size > 0 && size <= c.cfg.cache_bytes && tokio::fs::create_dir_all(&dir).await.is_ok() && room(&dir) {
                let tmp = dir.join(format!(".{hash}.part"));
                let t0 = std::time::Instant::now();
                match tokio::fs::copy(&src, &tmp).await {
                    Ok(_) => {
                        let _ = tokio::fs::rename(&tmp, dir.join(&hash)).await;
                        log(format!("cached {} MB locally in {:.1}s", size / 1_000_000, t0.elapsed().as_secs_f32()));
                    }
                    Err(e) => {
                        let _ = tokio::fs::remove_file(&tmp).await;
                        log(format!("couldn't cache a file locally: {e}"));
                    }
                }
                let max = c.cfg.cache_bytes;
                let _ = tokio::task::spawn_blocking(move || trim_cache(&dir, max)).await;
            }
            c.warming.lock().unwrap().remove(&hash);
        });
    }

    // -------------------------------------------------------------- tokens

    fn sign(&self, payload: &str) -> String {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.cfg.secret).unwrap();
        m.update(payload.as_bytes());
        B64.encode(m.finalize().into_bytes())
    }

    fn issue(&self, email: &str) -> String {
        let payload = format!("{}.{}", B64.encode(email), now() + TOKEN_DAYS * 86400);
        format!("c1.{payload}.{}", self.sign(&payload))
    }

    fn check_token(&self, token: &str) -> Option<String> {
        let rest = token.strip_prefix("c1.")?;
        let (payload, sig) = rest.rsplit_once('.')?;
        let expected = self.sign(payload);
        // constant-time compare
        if expected.len() != sig.len() || expected.bytes().zip(sig.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) != 0 {
            return None;
        }
        let (email, exp) = payload.split_once('.')?;
        if exp.parse::<u64>().ok()? < now() {
            return None;
        }
        String::from_utf8(B64.decode(email).ok()?).ok()
    }

    // -------------------------------------------------------------- Cloudflare Access

    async fn cf_key(&self, kid: &str) -> Option<RsaPublicKey> {
        let mut keys = self.keys.lock().await;
        if keys.1.get(kid).is_none() && now() - keys.0 > 60 {
            let url = format!("https://{}.cloudflareaccess.com/cdn-cgi/access/certs", self.cfg.cf_team);
            match self.http.get(&url).send().await {
                Ok(r) => {
                    if let Ok(v) = r.json::<serde_json::Value>().await {
                        let mut map = HashMap::new();
                        for k in v["keys"].as_array().into_iter().flatten() {
                            let (Some(id), Some(n), Some(e)) = (k["kid"].as_str(), k["n"].as_str(), k["e"].as_str()) else {
                                continue;
                            };
                            let (Ok(n), Ok(e)) = (B64.decode(n), B64.decode(e)) else { continue };
                            if let Ok(pk) = RsaPublicKey::new(BigUint::from_bytes_be(&n), BigUint::from_bytes_be(&e)) {
                                map.insert(id.to_string(), pk);
                            }
                        }
                        if !map.is_empty() {
                            *keys = (now(), map);
                        }
                    }
                }
                Err(e) => log(format!("can't fetch Cloudflare keys: {e}")),
            }
        }
        keys.1.get(kid).cloned()
    }

    /// The email in a valid Cloudflare Access token for our app, else None.
    async fn cf_email(&self, jwt: &str) -> Option<String> {
        let mut parts = jwt.split('.');
        let (h, p, s) = (parts.next()?, parts.next()?, parts.next()?);
        let header: serde_json::Value = serde_json::from_slice(&B64.decode(h).ok()?).ok()?;
        if header["alg"] != "RS256" {
            return None;
        }
        let key = self.cf_key(header["kid"].as_str()?).await?;
        let sig = rsa::pkcs1v15::Signature::try_from(B64.decode(s).ok()?.as_slice()).ok()?;
        VerifyingKey::<Sha256>::new(key).verify(format!("{h}.{p}").as_bytes(), &sig).ok()?;
        let claims: serde_json::Value = serde_json::from_slice(&B64.decode(p).ok()?).ok()?;
        let aud_ok = match &claims["aud"] {
            serde_json::Value::String(a) => a == &self.cfg.cf_aud,
            serde_json::Value::Array(a) => a.iter().any(|x| x == &self.cfg.cf_aud),
            _ => false,
        };
        let iss_ok = claims["iss"] == format!("https://{}.cloudflareaccess.com", self.cfg.cf_team);
        let exp_ok = claims["exp"].as_f64().unwrap_or(0.0) > now() as f64;
        if !(aud_ok && iss_ok && exp_ok) {
            return None;
        }
        claims["email"].as_str().map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty())
    }

    /// May this person use collab? Owners and the allow list always; everyone else
    /// needs an active account in the user directory that accepted the privacy notice.
    /// Returns their display name.
    async fn allowed(&self, email: &str) -> Result<String, String> {
        self.allowed_via(email, "google", "").await
    }

    /// Who may use Crate: owners and CRATE_COLLAB_ALLOW, then the admin panel (allowed / blocked),
    /// then an active account in the user directory. Anyone else is put on the admin panel's waiting list.
    async fn allowed_via(&self, email: &str, via: &str, seen_name: &str) -> Result<String, String> {
        let fallback = if seen_name.is_empty() { email.split('@').next().unwrap_or(email).to_string() } else { seen_name.to_string() };
        if self.cfg.owners.iter().any(|o| o == email) || self.cfg.allow.iter().any(|o| o == email) {
            return Ok(self.uplink_user(email).await.ok().flatten().map(|u| u.0).unwrap_or(fallback));
        }
        let decided = self.data.read().await.access.get(email).map(|a| a.status.clone());
        match decided.as_deref() {
            Some("blocked") => return Err("You don't have access to Crate Collab.".into()),
            Some("allowed") => return Ok(self.uplink_user(email).await.ok().flatten().map(|u| u.0).unwrap_or(fallback)),
            _ => {}
        }
        let why = match self.uplink_user(email).await {
            Ok(Some((name, true))) => return Ok(name),
            Ok(Some((name, false))) => (name, "Your account isn't active yet. The server owner has been asked to let you in; try again once you get the OK."),
            Ok(None) => (fallback, "The server owner has been asked to let you in. Try again once you get the OK."),
            Err(e) => return Err(e),
        };
        // put them on the waiting list (once)
        let mut d = self.data.write().await;
        if !d.access.contains_key(email) {
            d.access.insert(email.to_string(), Access { status: "pending".into(), role: String::new(), name: why.0.clone(), at: now(), via: via.into() });
            let _ = self.save(&d).await;
            log(format!("access request from {email} ({via})"));
        }
        Err(why.1.into())
    }

    /// (name, active-and-consented) from the user directory's list.
    async fn uplink_user(&self, email: &str) -> Result<Option<(String, bool)>, String> {
        let (Some(url), Some(token)) = (&self.cfg.uplink_url, &self.cfg.uplink_token) else {
            return Ok(None);
        };
        let r = self
            .http
            .get(format!("{url}/users"))
            .header("X-Update-Token", token)
            .send()
            .await
            .map_err(|e| format!("Can't reach the user directory to check your account ({e}). Try again later."))?;
        let v: serde_json::Value = r.json().await.map_err(|e| format!("The user directory answered strangely: {e}"))?;
        let user = v["users"].as_array().into_iter().flatten().find(|u| u["email"].as_str().map(|e| e.eq_ignore_ascii_case(email)) == Some(true));
        Ok(user.map(|u| {
            let name = u["name"].as_str().unwrap_or(email).to_string();
            let active = u["status"] == "active" && (u["role"] == "admin" || !u["consent"].is_null());
            (name, active)
        }))
    }

    /// Owners (admins) and moderators: they run the admin panel. Moderators can let people
    /// in or block them and give or take the plain check; owners can do everything.
    fn is_staff(&self, d: &Data, email: &str) -> bool {
        self.cfg.owners.iter().any(|o| o == email) || d.people.get(email).map(|p| p.moderator).unwrap_or(false)
    }

    async fn user_from(&self, headers: &HeaderMap) -> Result<String, Response> {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        let email = self.check_token(token).ok_or_else(|| err(StatusCode::UNAUTHORIZED, "Sign in again"))?;
        if self.data.read().await.access.get(&email).map(|a| a.status == "blocked").unwrap_or(false) {
            return Err(err(StatusCode::FORBIDDEN, "You don't have access to Crate Collab"));
        }
        Ok(email)
    }
}

// ------------------------------------------------------------------ storage

fn gb_to_bytes(gb: f64) -> u64 {
    (gb * 1024.0 * 1024.0 * 1024.0) as u64
}

/// Keep this much of the disk free no matter what (the OS, logs and Docker need room too).
const DISK_RESERVE: u64 = 2 * 1024 * 1024 * 1024;

/// Bytes used per project owner: every file in their projects (versions + stems),
/// counted once per owner even when the same file is in several of their projects.
fn usage(d: &Data) -> BTreeMap<String, u64> {
    let mut seen: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    let mut used: BTreeMap<String, u64> = BTreeMap::new();
    for p in d.projects.values() {
        let mine = seen.entry(p.owner.clone()).or_default();
        let files = p
            .versions
            .iter()
            .map(|v| (&v.hash, v.size))
            .chain(p.versions.iter().filter_map(|v| v.audio.as_ref().map(|a| (&a.hash, a.size))))
            .chain(p.requests.iter().flat_map(|r| r.stems.iter().map(|s| (&s.hash, s.size))));
        for (hash, size) in files {
            if mine.insert(hash.clone()) {
                *used.entry(p.owner.clone()).or_default() += size;
            }
        }
    }
    used
}

/// Every file the projects point at (hash → size), across all owners.
fn referenced(d: &Data) -> BTreeMap<String, u64> {
    let mut all = BTreeMap::new();
    for p in d.projects.values() {
        for v in &p.versions {
            all.insert(v.hash.clone(), v.size);
            if let Some(a) = &v.audio {
                all.insert(a.hash.clone(), a.size);
            }
        }
        for s in p.requests.iter().flat_map(|r| r.stems.iter()) {
            all.insert(s.hash.clone(), s.size);
        }
        // stems kept with a version, and the cover art (these were missing: "Clean up" would
        // have deleted them)
        for s in p.versions.iter().flat_map(|v| v.stems.iter()) {
            all.insert(s.hash.clone(), s.size);
        }
        if let Some(cv) = p.release.as_ref().and_then(|r| r.cover.as_ref()) {
            all.entry(cv.clone()).or_insert(0);
        }
    }
    all
}

/// (total, available to us) bytes on the disk holding `dir`.
#[cfg(unix)]
fn disk_space(dir: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let block = st.f_frsize as u64;
    Some((st.f_blocks as u64 * block, st.f_bavail as u64 * block))
}
#[cfg(not(unix))]
fn disk_space(_dir: &std::path::Path) -> Option<(u64, u64)> {
    None
}

fn fmt_gb(b: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if b as f64 >= 1024.0 * MB {
        format!("{:.1} GB", b as f64 / (1024.0 * MB))
    } else {
        format!("{:.0} MB", (b as f64 / MB).max(1.0))
    }
}

impl Collab {
    /// How much this person may store in projects they own; None = no limit.
    fn quota(&self, d: &Data, email: &str) -> Option<u64> {
        if self.cfg.owners.iter().any(|o| o == email) {
            return None;
        }
        match d.people.get(email).and_then(|p| p.quota_mb) {
            Some(0) => None,
            Some(mb) => Some(mb * 1024 * 1024),
            None => self.cfg.default_quota,
        }
    }

    /// Refuse an upload into `owner`'s project when their storage or the server's disk is full.
    /// `incoming` is the upload's size when the client sent it (Content-Length).
    fn check_room(&self, d: &Data, owner: &str, uploader: &str, incoming: u64) -> Result<(), Response> {
        if let Some((_, avail)) = disk_space(&self.cfg.dir) {
            if avail < incoming + DISK_RESERVE {
                log(format!("upload refused: disk almost full ({} free)", fmt_gb(avail)));
                return Err(err(StatusCode::INSUFFICIENT_STORAGE, "The Crate server is almost out of disk space. The server owner has been told; try again later."));
            }
        }
        if let Some(q) = self.quota(d, owner) {
            let used = usage(d).get(owner).copied().unwrap_or(0);
            if used + incoming > q {
                let whose = if owner == uploader { "Your".to_string() } else { format!("{}'s", d.people.get(owner).map(|p| p.shown()).unwrap_or_else(|| owner.to_string())) };
                return Err(err(
                    StatusCode::INSUFFICIENT_STORAGE,
                    &format!("{whose} Crate storage is full ({} of {}). Free up space or ask for more.", fmt_gb(used), fmt_gb(q)),
                ));
            }
        }
        Ok(())
    }
}

fn content_length(h: &HeaderMap) -> u64 {
    h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Admin: disk, total and per-person storage.
async fn admin_storage(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if !c.cfg.owners.contains(&email) {
        return err(StatusCode::FORBIDDEN, "Only the owner can see storage");
    }
    let d = c.data.read().await;
    let used = usage(&d);
    let refs = referenced(&d);
    let in_use: u64 = refs.values().sum();
    // files on disk that no project points at any more (leftovers)
    let blobs = c.cfg.dir.join("blobs");
    let (mut on_disk, mut orphans, mut orphan_bytes) = (0u64, 0usize, 0u64);
    if let Ok(rd) = std::fs::read_dir(&blobs) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            on_disk += len;
            if !name.starts_with('.') && !refs.contains_key(&name) {
                orphans += 1;
                orphan_bytes += len;
            }
        }
    }
    let mut emails: Vec<String> = used.keys().cloned().chain(d.people.keys().cloned()).collect();
    emails.sort();
    emails.dedup();
    let mut people: Vec<serde_json::Value> = emails
        .iter()
        .map(|e| {
            let p = d.people.get(e);
            json!({
                "email": e,
                "name": p.map(|p| p.shown()).unwrap_or_default(),
                "used": used.get(e).copied().unwrap_or(0),
                "quota": c.quota(&d, e),
                "custom": p.and_then(|p| p.quota_mb),
                "owner": c.cfg.owners.contains(e),
                "projects": d.projects.values().filter(|pr| &pr.owner == e).count(),
            })
        })
        .collect();
    people.sort_by(|a, b| b["used"].as_u64().cmp(&a["used"].as_u64()));
    let disk = disk_space(&c.cfg.dir).map(|(total, avail)| json!({ "total": total, "free": avail }));
    Json(json!({
        "ok": true,
        "disk": disk,
        "collab": in_use,
        "on_disk": on_disk,
        "orphans": orphans,
        "orphan_bytes": orphan_bytes,
        "default_quota": c.cfg.default_quota,
        "reserve": DISK_RESERVE,
        "people": people,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct QuotaBody {
    email: String,
    /// GB for projects they own; null = server default, 0 = no limit
    gb: Option<f64>,
}

/// Admin: give someone more (or less) storage.
async fn admin_quota(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<QuotaBody>) -> Response {
    let me = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if !c.cfg.owners.contains(&me) {
        return err(StatusCode::FORBIDDEN, "Only the owner can change storage");
    }
    if b.gb.map_or(false, |g| !(0.0..=100_000.0).contains(&g)) {
        return err(StatusCode::BAD_REQUEST, "Storage must be between 0 and 100000 GB");
    }
    let mut d = c.data.write().await;
    let who = match resolve_who(&d, &b.email) {
        Ok(e) => e,
        Err(m) => return err(StatusCode::BAD_REQUEST, &m),
    };
    let Some(p) = d.people.get_mut(&who) else { return err(StatusCode::NOT_FOUND, "They haven't signed in yet") };
    // any amount above 0 is at least 1 MB, so a tiny number never turns into "no limit"
    p.quota_mb = b.gb.map(|g| if g > 0.0 { ((g * 1024.0).round() as u64).max(1) } else { 0 });
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{me} set storage for {who}: {:?} GB", b.gb));
    let q = c.quota(&d, &who);
    Json(json!({ "ok": true, "email": who, "quota": q })).into_response()
}

/// Admin: delete files on disk that no project points at any more.
async fn admin_cleanup(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let me = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if !c.cfg.owners.contains(&me) {
        return err(StatusCode::FORBIDDEN, "Only the owner can clean up");
    }
    // hold the write lock so no upload can reference a file while we delete
    let d = c.data.write().await;
    let refs = referenced(&d);
    let (mut n, mut freed) = (0usize, 0u64);
    let old = SystemTime::now() - Duration::from_secs(3600);
    if let Ok(rd) = std::fs::read_dir(c.cfg.dir.join("blobs")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(md) = e.metadata() else { continue };
            // unfinished uploads start with '.', and anything newer than an hour may be in flight
            let leftover = name.starts_with('.') && md.modified().map_or(false, |t| t < old);
            let unused = !name.starts_with('.') && !refs.contains_key(&name) && md.modified().map_or(false, |t| t < old);
            if (leftover || unused) && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
                freed += md.len();
            }
        }
    }
    drop(d);
    log(format!("{me} cleaned up {n} unused file(s), {} freed", fmt_gb(freed)));
    Json(json!({ "ok": true, "removed": n, "freed": freed })).into_response()
}

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "ok": false, "error": msg }))).into_response()
}

// ------------------------------------------------------------------ views

#[derive(Serialize)]
struct ProjectSummary {
    id: String,
    name: String,
    owner: String,
    members: Vec<String>,
    versions: usize,
    last: Option<u64>,
    open_requests: usize,
    /// Library: "in progress" | "mixing" | "mastered" | "released" (date passed counts as released)
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    title: String,
}

fn summary(p: &Project) -> ProjectSummary {
    ProjectSummary {
        id: p.id.clone(),
        name: p.name.clone(),
        owner: p.owner.clone(),
        members: p.members.clone(),
        versions: p.versions.len(),
        last: p.versions.last().map(|v| v.at),
        open_requests: p.requests.iter().filter(|r| !r.done).count(),
        status: release_status(p.release.as_ref()),
        cover: p.release.as_ref().and_then(|r| r.cover.clone()),
        title: p.release.as_ref().map(|r| r.title.clone()).unwrap_or_default(),
    }
}

fn today() -> String {
    let days = (now() / 86400) as i64;
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

fn release_status(r: Option<&Release>) -> String {
    let Some(r) = r else { return "in progress".into() };
    if !r.date.is_empty() && r.date <= today() {
        return "released".into();
    }
    match r.status.as_str() {
        "mixing" | "mastered" | "released" => r.status.clone(),
        _ => "in progress".into(),
    }
}

impl Person {
    /// The name everyone sees.
    fn shown(&self) -> String {
        if self.display.trim().is_empty() { self.name.clone() } else { self.display.clone() }
    }
}

fn is_member(p: &Project, email: &str) -> bool {
    p.owner == email || p.members.iter().any(|m| m == email)
}

/// Lower-case a wished-for username and check it: 3–20 of a-z 0-9 _ . starting with a letter or digit.
fn clean_username(s: &str) -> Result<String, &'static str> {
    let u = s.trim().trim_start_matches('@').to_lowercase();
    if u.len() < 3 || u.len() > 20 {
        return Err("A username is 3 to 20 characters");
    }
    if !u.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '.') {
        return Err("Use only letters, numbers, _ and .");
    }
    if !u.chars().next().unwrap().is_ascii_alphanumeric() {
        return Err("Start with a letter or a number");
    }
    Ok(u)
}

fn username_taken(d: &Data, u: &str, except: &str) -> bool {
    d.people.iter().any(|(e, p)| e != except && p.username == u)
}

/// A free username for someone new, from their name or the start of their email.
fn make_username(d: &Data, email: &str) -> String {
    let from = d.people.get(email).map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| email.split('@').next().unwrap_or("user").to_string());
    let mut base: String = from
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' { ch } else { '_' })
        .collect();
    base = base.trim_matches(|ch| ch == '_' || ch == '.').chars().take(16).collect();
    while base.contains("__") {
        base = base.replace("__", "_");
    }
    if base.len() < 3 {
        base = format!("user{base}");
    }
    let mut u = base.clone();
    let mut n = 2;
    while username_taken(d, &u, email) {
        u = format!("{base}{n}");
        n += 1;
    }
    u
}

/// "someone@gmail.com" stays as is; "@name" or "name" (no @ in the middle) becomes that user's email.
fn resolve_who(d: &Data, s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.contains('@') && !s.starts_with('@') {
        return Ok(s.to_lowercase());
    }
    let u = s.trim_start_matches('@').to_lowercase();
    d.people
        .iter()
        .find(|(_, p)| p.username == u)
        .map(|(e, _)| e.clone())
        .ok_or_else(|| format!("Nobody called @{u} has signed in to Crate yet. Use their Google email instead."))
}

/// Everyone in the list with a blue check: owners always, others when an owner gave one.
fn checks(d: &Data, owners: &[String], emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut v: Vec<String> = emails
        .into_iter()
        .filter(|e| owners.contains(e) || d.people.get(e).map(|p| p.verified).unwrap_or(false))
        .filter(|e| !d.people.get(e).map(|p| p.hide_check).unwrap_or(false))
        .collect();
    v.sort();
    v.dedup();
    json!(v)
}

/// Someone's badges, in display order: one diamond ("vip" > "friend" > "verified"),
/// then role squares ("mod", "donator"). Empty when they hid their check.
fn badge_list(owners: &[String], email: &str, p: Option<&Person>) -> Vec<&'static str> {
    if p.map(|p| p.hide_check).unwrap_or(false) {
        return vec![];
    }
    let owner = owners.iter().any(|o| o == email);
    let mut v = vec![];
    match p {
        Some(p) if p.vip => v.push("vip"),
        Some(p) if p.gold => v.push("friend"),
        Some(p) if p.verified => v.push("verified"),
        _ if owner => v.push("verified"),
        _ => {}
    }
    if owner {
        v.push("admin");
    } else if p.map(|p| p.moderator).unwrap_or(false) {
        v.push("mod");
    }
    if p.map(|p| p.donator).unwrap_or(false) {
        v.push("donator");
    }
    v
}

/// email → badges, for everyone in the list who has any.
fn badges(d: &Data, owners: &[String], emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for e in emails {
        let b = badge_list(owners, &e, d.people.get(&e));
        if !b.is_empty() {
            m.insert(e, json!(b));
        }
    }
    serde_json::Value::Object(m)
}

/// Who of these shows a gold check (close friends; not hidden by themselves).
fn golds(d: &Data, emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut v: Vec<String> = emails
        .into_iter()
        .filter(|e| d.people.get(e).map(|p| p.gold && !p.hide_check).unwrap_or(false))
        .collect();
    v.sort();
    v.dedup();
    json!(v)
}

/// email → @username for everyone in the list who has one.
fn handles(d: &Data, emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for e in emails {
        if let Some(p) = d.people.get(&e).filter(|p| !p.username.is_empty()) {
            m.insert(e, json!(p.username));
        }
    }
    serde_json::Value::Object(m)
}

/// email → profile picture address, for people who have one.
fn avatars(d: &Data, emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for e in emails {
        if let Some(a) = d.people.get(&e).map(|p| &p.avatar).filter(|a| !a.is_empty()) {
            m.insert(e, json!(avatar_url(a)));
        }
    }
    serde_json::Value::Object(m)
}

fn avatar_url(file: &str) -> String {
    format!("/collab/api/avatars/{file}")
}

const MAX_AVATAR: usize = 2 * 1024 * 1024;

/// What kind of picture this is, from its first bytes (never trust the file name).
fn image_kind(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some(("png", "image/png"))
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("jpg", "image/jpeg"))
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

/// A picture file name we made ourselves: 64 hex chars + a known extension.
fn clean_avatar_name(f: &str) -> Option<(&str, &'static str)> {
    let (hash, ext) = f.split_once('.')?;
    let mime = match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return None,
    };
    (hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())).then_some((hash, mime))
}

impl Collab {
    fn avatar_dir(&self) -> PathBuf {
        self.cfg.dir.join("avatars")
    }
    /// Remove a picture file when nobody uses it any more.
    async fn drop_avatar_if_unused(&self, d: &Data, file: &str) {
        if !file.is_empty() && clean_avatar_name(file).is_some() && !d.people.values().any(|p| p.avatar == file) {
            let _ = tokio::fs::remove_file(self.avatar_dir().join(file)).await;
        }
    }
}

/// Upload a profile picture (raw PNG, JPEG or WebP, at most 2 MB; the page makes it 256 px).
async fn set_avatar(State(c): State<SharedCollab>, req: Request) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let bytes = match axum::body::to_bytes(req.into_body(), MAX_AVATAR).await {
        Ok(b) => b,
        Err(_) => return err(StatusCode::PAYLOAD_TOO_LARGE, "Pictures can be 2 MB at most"),
    };
    let Some((ext, _)) = image_kind(&bytes) else {
        return err(StatusCode::BAD_REQUEST, "Use a PNG, JPEG or WebP picture");
    };
    let file = format!("{:x}.{ext}", Sha256::digest(&bytes));
    let dir = c.avatar_dir();
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
    }
    let dest = dir.join(&file);
    if !dest.exists() {
        let tmp = dir.join(format!(".up-{}", rand_hex(6)));
        if let Err(e) = tokio::fs::write(&tmp, &bytes).await.and(tokio::fs::rename(&tmp, &dest).await) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
    }
    let mut d = c.data.write().await;
    let Some(p) = d.people.get_mut(&email) else { return err(StatusCode::NOT_FOUND, "Sign in again first") };
    let old = std::mem::replace(&mut p.avatar, file.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    if old != file {
        c.drop_avatar_if_unused(&d, &old).await;
    }
    Json(json!({ "ok": true, "avatar": avatar_url(&file) })).into_response()
}

async fn remove_avatar(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.people.get_mut(&email) else { return err(StatusCode::NOT_FOUND, "Sign in again first") };
    let old = std::mem::take(&mut p.avatar);
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    c.drop_avatar_if_unused(&d, &old).await;
    Json(json!({ "ok": true })).into_response()
}

/// Profile pictures are public (an <img> can't send the sign-in token); the names are
/// content hashes, so they can't be guessed or listed.
async fn get_avatar(State(c): State<SharedCollab>, UrlPath(file): UrlPath<String>) -> Response {
    let Some((_, mime)) = clean_avatar_name(&file) else { return err(StatusCode::NOT_FOUND, "No such picture") };
    match tokio::fs::read(c.avatar_dir().join(&file)).await {
        Ok(b) => Response::builder()
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .header("X-Content-Type-Options", "nosniff")
            .header("Content-Security-Policy", "default-src 'none'")
            .body(Body::from(b))
            .unwrap(),
        Err(_) => err(StatusCode::NOT_FOUND, "No such picture"),
    }
}

// ------------------------------------------------------------------ contact book

fn clean_email(s: &str) -> Option<String> {
    let e = s.trim().to_lowercase();
    let (user, host) = e.split_once('@')?;
    let ok = !user.is_empty()
        && host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && e.len() <= 254
        && e.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c));
    ok.then_some(e)
}

/// Your contact book: everyone you've made something with (from Crate) plus the people you
/// added yourself (maybe not on Crate yet).
async fn contacts(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let mut book: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for p in d.projects.values().filter(|p| is_member(p, &email)) {
        for m in std::iter::once(&p.owner).chain(p.members.iter()).filter(|m| **m != email) {
            let e = book.entry(m.clone()).or_insert_with(|| {
                let pe = d.people.get(m);
                json!({
                    "email": m,
                    "name": pe.map(|x| x.shown()).unwrap_or_else(|| m.split('@').next().unwrap_or("").to_string()),
                    "username": pe.map(|x| x.username.clone()).unwrap_or_default(),
                    "discord": pe.map(|x| x.discord_name.clone()).unwrap_or_default(),
                    "avatar": pe.filter(|x| !x.avatar.is_empty()).map(|x| avatar_url(&x.avatar)),
                    "on_crate": pe.is_some(),
                    "projects": 0, "note": "", "saved": false,
                })
            });
            e["projects"] = json!(e["projects"].as_u64().unwrap_or(0) + 1);
        }
    }
    for ct in d.contacts.get(&email).into_iter().flatten() {
        let pe = d.people.get(&ct.email);
        let e = book.entry(ct.email.clone()).or_insert_with(|| {
            json!({
                "email": ct.email,
                "name": pe.map(|x| x.shown()).unwrap_or_default(),
                "username": pe.map(|x| x.username.clone()).unwrap_or_default(),
                "discord": pe.map(|x| x.discord_name.clone()).unwrap_or_default(),
                "avatar": pe.filter(|x| !x.avatar.is_empty()).map(|x| avatar_url(&x.avatar)),
                "on_crate": pe.is_some(),
                "projects": 0,
            })
        });
        // your own name for them wins when they're not on Crate yet
        if !ct.name.is_empty() && (pe.is_none() || e["name"].as_str().unwrap_or("").is_empty()) {
            e["name"] = json!(ct.name);
        }
        e["note"] = json!(ct.note);
        e["saved"] = json!(true);
    }
    let mut list: Vec<serde_json::Value> = book.into_values().collect();
    list.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
    let checked = checks(&d, &c.cfg.owners, list.iter().filter_map(|v| v["email"].as_str().map(String::from)).collect::<Vec<_>>());
    let gold = golds(&d, list.iter().filter_map(|v| v["email"].as_str().map(String::from)).collect::<Vec<_>>());
    // projects you own, to add someone to in one click
    let mine: Vec<serde_json::Value> = d.projects.values().filter(|p| p.owner == email).map(|p| json!({ "id": p.id, "name": p.name, "members": p.members })).collect();
    let bd = badges(&d, &c.cfg.owners, list.iter().filter_map(|v| v["email"].as_str().map(String::from)).collect::<Vec<_>>());
    Json(json!({ "ok": true, "contacts": list, "verified": checked, "gold": gold, "badges": bd, "my_projects": mine })).into_response()
}

#[derive(Deserialize)]
struct ContactBody {
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    note: String,
}

/// Add (or update) someone in your contact book.
async fn save_contact(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<ContactBody>) -> Response {
    let me = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    // @username works too
    let email = match b.email.trim().strip_prefix('@') {
        Some(_) => match resolve_who(&d, &b.email) {
            Ok(e) => e,
            Err(m) => return err(StatusCode::BAD_REQUEST, &m),
        },
        None => match clean_email(&b.email) {
            Some(e) => e,
            None => return err(StatusCode::BAD_REQUEST, "That doesn't look like an email address"),
        },
    };
    if email == me {
        return err(StatusCode::BAD_REQUEST, "That's you");
    }
    let book = d.contacts.entry(me.clone()).or_default();
    if book.len() >= 500 && !book.iter().any(|x| x.email == email) {
        return err(StatusCode::BAD_REQUEST, "Your contact book is full (500 people)");
    }
    let name: String = b.name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    let note: String = b.note.trim().chars().filter(|c| !c.is_control()).take(200).collect();
    match book.iter_mut().find(|x| x.email == email) {
        Some(x) => {
            x.name = name;
            x.note = note;
        }
        None => book.push(Contact { email: email.clone(), name, note, added: now() }),
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "email": email })).into_response()
}

async fn delete_contact(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(who): UrlPath<String>) -> Response {
    let me = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let who = who.trim().to_lowercase();
    let mut d = c.data.write().await;
    if let Some(book) = d.contacts.get_mut(&me) {
        book.retain(|x| x.email != who);
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true })).into_response()
}

// ------------------------------------------------------------------ send a version to Discord

#[derive(Deserialize)]
struct ShareBody {
    #[serde(default)]
    message: String,
}

/// Any member: post this version in the project's Discord channel (if the owner connected one).
async fn share_version_discord(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath((id, n)): UrlPath<(String, u32)>,
    Json(b): Json<ShareBody>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let (url, title, text, link, pname) = {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
        let Some(v) = p.versions.iter().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "That version doesn't exist") };
        if c.cfg.demo {
            return err(StatusCode::BAD_REQUEST, "This is the demo server: posting to Discord is switched off here.");
        }
        let Some(url) = d.webhooks.get(&id).cloned() else {
            return err(StatusCode::BAD_REQUEST, "This project has no Discord channel yet. The owner can connect one on the project page.");
        };
        let who = d.people.get(&email).map(|x| x.shown()).unwrap_or_else(|| email.clone());
        let by = d.people.get(&v.by).map(|x| x.shown()).unwrap_or_else(|| v.by.clone());
        let msg: String = b.message.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(500).collect();
        let mut lines = vec![];
        if !msg.is_empty() {
            lines.push(format!("“{msg}”"));
        }
        let mut bits = vec![v.file.clone(), format!("by {by}")];
        if let Some(t) = v.flp.as_ref().and_then(|f| f.tempo) {
            bits.push(format!("{} BPM", (t * 100.0).round() / 100.0));
        }
        lines.push(bits.join(" · "));
        if !v.note.is_empty() {
            lines.push(format!("Note: {}", v.note));
        }
        let link = format!("{}/collab/#/p/{id}", c.cfg.public_url.trim_end_matches('/'));
        (url, format!("{who} shared v{n}"), lines.join("\n"), link, p.name.clone())
    };
    {
        let key = format!("{id}#{n}");
        let mut sh = c.shared.lock().await;
        if sh.get(&key).map_or(false, |t| now().saturating_sub(*t) < 30) {
            return err(StatusCode::TOO_MANY_REQUESTS, "Just posted that one. Wait a moment before sending it again.");
        }
        sh.insert(key, now());
    }
    let body = json!({
        "username": "Crate",
        "allowed_mentions": { "parse": [] },
        "embeds": [{ "title": title, "description": text, "url": link, "color": 0xff7a1a,
                     "footer": { "text": format!("{pname} · Crate Collab") } }]
    });
    match c.http.post(url).json(&body).send().await {
        Ok(r) if r.status().is_success() => {
            log(format!("{email} shared v{n} of {id} on Discord"));
            Json(json!({ "ok": true })).into_response()
        }
        Ok(r) => {
            log(format!("discord webhook for {id} answered {}", r.status()));
            err(StatusCode::BAD_GATEWAY, "Discord didn't accept it. The channel's webhook may have been deleted; the owner can connect it again.")
        }
        Err(e) => {
            log(format!("discord webhook for {id} failed: {e}"));
            err(StatusCode::BAD_GATEWAY, "Couldn't reach Discord right now")
        }
    }
}

fn names(d: &Data, emails: impl IntoIterator<Item = String>) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for e in emails {
        let n = d.people.get(&e).map(|p| p.shown()).unwrap_or_else(|| e.split('@').next().unwrap_or(&e).to_string());
        m.insert(e, json!(n));
    }
    serde_json::Value::Object(m)
}

// ------------------------------------------------------------------ handlers

#[derive(Deserialize)]
struct LoginQuery {
    nonce: Option<String>,
}

const PAGE_STYLE: &str = "body{background:#121315;color:#d9dcdf;font:15px/1.5 Inter,Segoe UI,system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;-webkit-font-smoothing:antialiased;border-top:6px solid transparent;border-image:repeating-linear-gradient(-45deg,#ff7a1a 0 8px,#141414 8px 16px) 6}main{max-width:460px;padding:32px;background:#1d1f23;border:1px solid #2f333a;border-radius:20px}h1{font:800 14px/1 JetBrains Mono,Consolas,monospace;letter-spacing:.28em;margin:0 0 18px;display:flex;align-items:center;gap:8px;color:#d9dcdf}h1 b{color:#ff7a1a}a{color:#ff7a1a}.btn{display:block;text-align:center;padding:12px 18px;border-radius:999px;background:#ff7a1a;color:#141414;font-weight:700;text-decoration:none}.btn.discord{background:#5865f2;color:#fff}.choices{display:flex;flex-direction:column;gap:10px}.dim{color:#8b9098;font-size:13px}";

fn page(title: &str, body: &str) -> Response {
    Html(format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>{title}</title><style>{PAGE_STYLE}</style><main><h1><b>▣</b> CRATE <b>COLLAB</b></h1>{body}</main>"
    ))
    .into_response()
}

/// Behind Cloudflare Access: turns the Access login into a Crate token.
async fn login(State(c): State<SharedCollab>, Query(q): Query<LoginQuery>, headers: HeaderMap) -> Response {
    let jwt = headers.get("cf-access-jwt-assertion").and_then(|v| v.to_str().ok()).unwrap_or("");
    let Some(email) = c.cf_email(jwt).await else {
        return page("Crate", "<p>This page only works through <b>crate.evrytkn.com</b> (or crate.evrytkn.com) — sign in with Google.</p>");
    };
    let name = match c.allowed(&email).await {
        Ok(n) => n,
        Err(e) => {
            log(format!("sign-in refused for {email}: {e}"));
            return page("Crate", &format!("<p>Signed in as <b>{}</b>, but:</p><p>{}</p>", html_escape(&email), html_escape(&e)));
        }
    };
    finish_login(&c, &email, &name, q.nonce, None).await
}

/// After Google or Discord said who this is: update the profile, issue a token, and hand it to
/// the desktop app (nonce) or the browser (localStorage).
async fn finish_login(c: &Collab, email: &str, name: &str, nonce: Option<String>, discord: Option<(String, String)>) -> Response {
    {
        let mut d = c.data.write().await;
        let fresh = make_username(&d, email);
        let p = d.people.entry(email.to_string()).or_insert_with(|| Person {
            name: name.to_string(),
            display: String::new(),
            username: String::new(),
            verified: false,
            gold: false,
            discord_id: String::new(),
            discord_name: String::new(),
            hide_check: false,
            quota_mb: None,
            avatar: String::new(),
            first_seen: now(),
            last_seen: 0,
            ..Default::default()
        });
        p.name = name.to_string();
        p.last_seen = now();
        if p.username.is_empty() {
            p.username = fresh;
        }
        if let Some((id, dn)) = discord {
            p.discord_id = id;
            p.discord_name = dn;
        }
        let snapshot = d.clone();
        drop(d);
        let _ = c.save(&snapshot).await;
    }
    let token = c.issue(email);
    log(format!("signed in: {email}"));
    let shown = c.data.read().await.people.get(email).map(|p| p.shown()).unwrap_or_else(|| name.to_string());
    if let Some(nonce) = nonce.filter(|n| n.len() >= 16 && n.len() <= 128) {
        let mut pending = c.pending.lock().await;
        pending.retain(|_, (_, t)| now() - *t < 600);
        pending.insert(nonce, (token, now()));
        return page("Crate — signed in", &format!("<p>Signed in as <b>{}</b>.</p><p>You can close this tab and go back to the Crate app.</p>", html_escape(&shown)));
    }
    let tok = serde_json::to_string(&token).unwrap();
    Html(format!(
        "<!doctype html><meta charset=utf-8><script>localStorage.setItem('crate.collab.token',{tok});location.replace('/collab/');</script>"
    ))
    .into_response()
}

#[derive(Deserialize)]
struct HideBody {
    hide: bool,
}

/// Show or hide your own blue check.
async fn set_hide_check(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<HideBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.people.get_mut(&email) else { return err(StatusCode::UNAUTHORIZED, "Sign in again") };
    p.hide_check = b.hide;
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "hide": b.hide })).into_response()
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

/// Your display name ("DJ Name" instead of what Google / the user directory calls you). Empty = back to that.
async fn set_name(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<NameBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let n: String = b.name.trim().chars().filter(|ch| !ch.is_control()).take(40).collect();
    let mut d = c.data.write().await;
    let Some(p) = d.people.get_mut(&email) else { return err(StatusCode::UNAUTHORIZED, "Sign in again") };
    p.display = n;
    let shown = p.shown();
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "name": shown })).into_response()
}

// ------------------------------------------------------------------ Discord

const DISCORD_API: &str = "https://discord.com/api";

impl Collab {
    fn discord_redirect(&self) -> String {
        format!("{}/collab/auth/discord/callback", self.cfg.public_url.trim_end_matches('/'))
    }

    /// Signed, short-lived OAuth state: what we're doing (login/link), for whom, and the app's nonce.
    fn discord_state(&self, kind: &str, email: &str, nonce: &str) -> String {
        let payload = B64.encode(json!({ "k": kind, "e": email, "n": nonce, "x": now() + 900 }).to_string());
        format!("{payload}.{}", self.sign(&payload))
    }

    fn check_discord_state(&self, state: &str) -> Option<serde_json::Value> {
        let (payload, sig) = state.rsplit_once('.')?;
        if !constant_eq(self.sign(payload).as_bytes(), sig.as_bytes()) {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&B64.decode(payload).ok()?).ok()?;
        (v["x"].as_u64()? > now()).then_some(v)
    }

    /// Discord account behind an OAuth code: (id, @username, display name, verified email).
    async fn discord_user(&self, code: &str) -> Result<(String, String, String, Option<String>), String> {
        let (Some(id), Some(secret)) = (&self.cfg.discord_id, &self.cfg.discord_secret) else {
            return Err("Discord sign-in isn't set up on this server".into());
        };
        let redirect = self.discord_redirect();
        let form = [("client_id", id.as_str()), ("client_secret", secret.as_str()), ("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect.as_str())];
        let tok: serde_json::Value = self
            .http
            .post(format!("{DISCORD_API}/oauth2/token"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(serde_urlencoded::to_string(form).unwrap_or_default())
            .send()
            .await
            .map_err(|e| format!("Can't reach Discord ({e})"))?
            .json()
            .await
            .map_err(|e| format!("Discord answered strangely: {e}"))?;
        let access = tok["access_token"].as_str().ok_or("Discord didn't accept the sign-in. Try again.")?;
        let u: serde_json::Value = self
            .http
            .get(format!("{DISCORD_API}/users/@me"))
            .bearer_auth(access)
            .send()
            .await
            .map_err(|e| format!("Can't reach Discord ({e})"))?
            .json()
            .await
            .map_err(|e| format!("Discord answered strangely: {e}"))?;
        let uid = u["id"].as_str().ok_or("Discord didn't say who you are")?.to_string();
        let uname = u["username"].as_str().unwrap_or("").to_string();
        let display = u["global_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&uname).to_string();
        let email = if u["verified"] == true { u["email"].as_str().map(|e| e.to_lowercase()) } else { None };
        Ok((uid, uname, display, email))
    }

    /// Post to a project's Discord channel, if it has a webhook. Never blocks the request.
    fn notify(&self, d: &Data, project: &str, title: String, text: String) {
        if self.cfg.demo {
            return;
        }
        let Some(url) = d.webhooks.get(project).cloned() else { return };
        let pname = d.projects.get(project).map(|p| p.name.clone()).unwrap_or_default();
        let link = format!("{}/collab/#/p/{project}", self.cfg.public_url.trim_end_matches('/'));
        let http = self.http.clone();
        let project = project.to_string();
        tokio::spawn(async move {
            let body = json!({
                "username": "Crate",
                "allowed_mentions": { "parse": [] },
                "embeds": [{ "title": title, "description": text, "url": link, "color": 0xff7a1a,
                             "footer": { "text": format!("{pname} · Crate Collab") } }]
            });
            if let Err(e) = http.post(url).json(&body).send().await {
                log(format!("discord webhook for {project} failed: {e}"));
            }
        });
    }
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

/// Only real Discord webhook URLs (so the server can't be pointed at anything else).
fn clean_webhook(u: &str) -> Option<String> {
    let u = u.trim();
    let ok = ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/", "https://canary.discord.com/api/webhooks/"]
        .iter()
        .any(|p| u.starts_with(p))
        && u.len() < 300
        && !u.contains(char::is_whitespace);
    ok.then(|| u.to_string())
}

/// Choose Google or Discord. The desktop app opens this with its nonce.
async fn signin(State(c): State<SharedCollab>, Query(q): Query<LoginQuery>) -> Response {
    let n = q.nonce.filter(|n| n.len() >= 16 && n.len() <= 128 && n.chars().all(|ch| ch.is_ascii_alphanumeric())).unwrap_or_default();
    let qs = if n.is_empty() { String::new() } else { format!("?nonce={n}") };
    let discord = if c.cfg.discord_id.is_some() {
        format!(r#"<a class="btn discord" href="/collab/auth/discord/start{qs}">Sign in with Discord</a>"#)
    } else {
        String::new()
    };
    page(
        "Crate — sign in",
        &format!(
            r#"<p>Sign in to Crate Collab.</p><p class="choices"><a class="btn" href="/collab/login{qs}">Sign in with Google</a>{discord}</p><p class="dim">Discord works once you've linked it on your Crate profile, or when your Discord email is the one you sign in with.</p>"#
        ),
    )
}

async fn discord_start(State(c): State<SharedCollab>, Query(q): Query<LoginQuery>) -> Response {
    let Some(id) = c.cfg.discord_id.clone() else { return page("Crate", "<p>Discord sign-in isn't set up yet.</p>") };
    let n = q.nonce.filter(|n| n.len() >= 16 && n.len() <= 128).unwrap_or_default();
    let state = c.discord_state("login", "", &n);
    axum::response::Redirect::to(&discord_authorize_url(&c, &id, &state)).into_response()
}

fn discord_authorize_url(c: &Collab, id: &str, state: &str) -> String {
    let q = serde_urlencoded::to_string([
        ("client_id", id),
        ("response_type", "code"),
        ("scope", "identify email"),
        ("redirect_uri", c.discord_redirect().as_str()),
        ("state", state),
        ("prompt", "none"),
    ])
    .unwrap_or_default();
    format!("https://discord.com/oauth2/authorize?{q}")
}

#[derive(Deserialize)]
struct DiscordCallback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn discord_callback(State(c): State<SharedCollab>, Query(q): Query<DiscordCallback>) -> Response {
    if q.error.is_some() {
        return page("Crate", r#"<p>Discord sign-in was cancelled.</p><p><a href="/collab/">Back to Crate</a></p>"#);
    }
    let (Some(code), Some(st)) = (q.code, q.state) else { return page("Crate", "<p>Something went missing on the way back from Discord. Try again.</p>") };
    let Some(state) = c.check_discord_state(&st) else { return page("Crate", "<p>This sign-in link expired. Try again.</p>") };
    let (uid, uname, display, demail) = match c.discord_user(&code).await {
        Ok(u) => u,
        Err(e) => return page("Crate", &format!("<p>{}</p>", html_escape(&e))),
    };
    let handle = if uname.is_empty() { display.clone() } else { format!("@{uname}") };

    // Linking from your profile: attach this Discord to the signed-in account.
    if state["k"] == "link" {
        let email = state["e"].as_str().unwrap_or("").to_string();
        let mut d = c.data.write().await;
        if d.people.iter().any(|(e, p)| *e != email && p.discord_id == uid) {
            return page("Crate", "<p>That Discord account is already linked to another Crate account.</p>");
        }
        let Some(p) = d.people.get_mut(&email) else { return page("Crate", "<p>Sign in to Crate first.</p>") };
        p.discord_id = uid;
        p.discord_name = handle.clone();
        if let Err(e) = c.save(&d).await {
            return page("Crate", &format!("<p>{}</p>", html_escape(&e)));
        }
        log(format!("{email} linked Discord {handle}"));
        return page(
            "Crate — Discord linked",
            &format!(r#"<p>Discord <b>{}</b> is now linked. Next time you can use <b>Sign in with Discord</b>.</p><p><a href="/collab/">Back to Crate</a></p>"#, html_escape(&handle)),
        );
    }

    // Signing in: a linked account first, else the Discord email if it's a verified one.
    let linked = c.data.read().await.people.iter().find(|(_, p)| p.discord_id == uid).map(|(e, _)| e.clone());
    let email = match (linked, demail) {
        (Some(e), _) => e,
        (None, Some(e)) => e,
        (None, None) => {
            return page("Crate", "<p>This Discord account isn't linked to Crate yet, and its email isn't verified.</p><p>Sign in with Google once, open your profile and choose <b>Link Discord</b>.</p>")
        }
    };
    let name = match c.allowed_via(&email, "discord", &display).await {
        Ok(n) => n,
        Err(e) => {
            log(format!("discord sign-in refused for {email}: {e}"));
            return page(
                "Crate",
                &format!(
                    "<p>Signed in with Discord as <b>{}</b>, but:</p><p>{}</p><p>If you use another email: sign in with Google once and link Discord on your profile.</p>",
                    html_escape(&handle),
                    html_escape(&e)
                ),
            );
        }
    };
    let nonce = state["n"].as_str().filter(|n| !n.is_empty()).map(String::from);
    finish_login(&c, &email, &name, nonce, Some((uid, handle))).await
}

/// Start linking Discord to the signed-in account (returns the Discord URL to open).
async fn discord_link(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let Some(id) = c.cfg.discord_id.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "Discord isn't set up on this server yet") };
    let state = c.discord_state("link", &email, "");
    Json(json!({ "ok": true, "url": discord_authorize_url(&c, &id, &state) })).into_response()
}

async fn discord_unlink(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    if let Some(p) = d.people.get_mut(&email) {
        p.discord_id.clear();
        p.discord_name.clear();
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true })).into_response()
}

/// Admin panel: everyone who has, wants or lost access, for owners only.
async fn admin_people(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    if !c.is_staff(&d, &email) {
        return err(StatusCode::FORBIDDEN, "Only the owner and moderators can open the admin panel");
    }
    let mut emails: Vec<String> = d.access.keys().chain(d.people.keys()).cloned().collect();
    emails.sort();
    emails.dedup();
    let rows: Vec<serde_json::Value> = emails
        .iter()
        .map(|e| {
            let a = d.access.get(e);
            let p = d.people.get(e);
            let projects = d.projects.values().filter(|pr| is_member(pr, e)).count();
            let status = if c.cfg.owners.contains(e) {
                "owner".to_string()
            } else {
                a.map(|a| a.status.clone()).unwrap_or_else(|| "uplink".into())
            };
            json!({
                "email": e,
                "name": p.map(|p| p.shown()).or_else(|| a.map(|a| a.name.clone())).unwrap_or_default(),
                "username": p.map(|p| p.username.clone()).unwrap_or_default(),
                "discord": p.map(|p| p.discord_name.clone()).unwrap_or_default(),
                "avatar": p.filter(|p| !p.avatar.is_empty()).map(|p| avatar_url(&p.avatar)),
                "status": status,
                "role": a.map(|a| a.role.clone()).unwrap_or_default(),
                "via": a.map(|a| a.via.clone()).unwrap_or_default(),
                "asked": a.map(|a| a.at),
                "last_seen": p.map(|p| p.last_seen),
                "verified": c.cfg.owners.contains(e) || p.map(|p| p.verified).unwrap_or(false),
                "gold": p.map(|p| p.gold).unwrap_or(false),
                "projects": projects,
            })
        })
        .collect();
    Json(json!({ "ok": true, "people": rows, "roles": ROLES })).into_response()
}

#[derive(Deserialize)]
struct AdminSet {
    email: String,
    /// allowed / blocked / pending / remove
    status: Option<String>,
    role: Option<String>,
}

/// Admin panel: let someone in (with a role), block them, or forget the decision.
async fn admin_set(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<AdminSet>) -> Response {
    let me = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    if !c.is_staff(&d, &me) {
        return err(StatusCode::FORBIDDEN, "Only the owner and moderators can change access");
    }
    let who = match resolve_who(&d, &b.email) {
        Ok(e) => e,
        Err(_) if b.email.contains('@') => b.email.trim().to_lowercase(),
        Err(m) => return err(StatusCode::BAD_REQUEST, &m),
    };
    if c.cfg.owners.contains(&who) {
        return err(StatusCode::BAD_REQUEST, "Owners always have access");
    }
    if !c.cfg.owners.contains(&me) && d.people.get(&who).map(|p| p.moderator).unwrap_or(false) {
        return err(StatusCode::FORBIDDEN, "Only the owner can change another moderator's access");
    }
    if let Some(r) = &b.role {
        if !ROLES.contains(&r.as_str()) {
            return err(StatusCode::BAD_REQUEST, "Unknown role");
        }
    }
    match b.status.as_deref() {
        Some("remove") => {
            d.access.remove(&who);
        }
        st => {
            let known_name = d.people.get(&who).map(|p| p.shown());
            let a = d.access.entry(who.clone()).or_insert_with(|| Access { status: "allowed".into(), role: String::new(), name: known_name.unwrap_or_default(), at: now(), via: "invite".into() });
            if let Some(st) = st {
                if !["allowed", "blocked", "pending"].contains(&st) {
                    return err(StatusCode::BAD_REQUEST, "Unknown status");
                }
                a.status = st.to_string();
            }
            if let Some(r) = b.role {
                a.role = r;
            }
            a.at = now();
        }
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{me} set access for {who}: {:?}", b.status));
    Json(json!({ "ok": true, "email": who })).into_response()
}

#[derive(Deserialize)]
struct WebhookBody {
    url: String,
}

/// Owner sets (or clears, with an empty url) the project's Discord channel webhook.
async fn set_webhook(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<WebhookBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    if d.projects.get(&id).map(|p| p.owner != email).unwrap_or(true) {
        return err(StatusCode::FORBIDDEN, "Only the project's owner can connect a Discord channel");
    }
    let connected = if b.url.trim().is_empty() {
        d.webhooks.remove(&id);
        false
    } else {
        let Some(u) = clean_webhook(&b.url) else {
            return err(StatusCode::BAD_REQUEST, "That's not a Discord webhook link (it starts with https://discord.com/api/webhooks/)");
        };
        d.webhooks.insert(id.clone(), u);
        true
    };
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    if connected {
        c.notify(&d, &id, "Crate is connected 🔗".into(), "Uploads, stem requests and delivered stems for this project will show up here.".into());
    }
    Json(json!({ "ok": true, "connected": connected })).into_response()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Desktop app: picks up the token after the browser sign-in (one time).
async fn claim(State(c): State<SharedCollab>, Query(q): Query<LoginQuery>) -> Response {
    let Some(nonce) = q.nonce else { return err(StatusCode::BAD_REQUEST, "nonce missing") };
    match c.pending.lock().await.remove(&nonce) {
        Some((token, t)) if now() - t < 600 => Json(json!({ "ok": true, "token": token })).into_response(),
        _ => (StatusCode::ACCEPTED, Json(json!({ "ok": false, "waiting": true }))).into_response(),
    }
}

async fn me(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let projects: Vec<_> = d.projects.values().filter(|p| is_member(p, &email)).map(summary).collect();
    // people you've made something with, and how many projects you share
    let mut together: BTreeMap<String, usize> = BTreeMap::new();
    for p in d.projects.values().filter(|p| is_member(p, &email)) {
        for m in std::iter::once(&p.owner).chain(p.members.iter()).filter(|m| **m != email) {
            *together.entry(m.clone()).or_default() += 1;
        }
    }
    let everyone: Vec<String> = projects.iter().flat_map(|p| std::iter::once(p.owner.clone()).chain(p.members.clone())).chain([email.clone()]).collect();
    Json(json!({
        "ok": true,
        "email": email,
        "name": d.people.get(&email).map(|p| p.shown()).unwrap_or_default(),
        "display": d.people.get(&email).map(|p| p.display.clone()).unwrap_or_default(),
        "username": d.people.get(&email).map(|p| p.username.clone()).unwrap_or_default(),
        "discord": d.people.get(&email).map(|p| p.discord_name.clone()).unwrap_or_default(),
        "discord_on": c.cfg.discord_id.is_some(),
        "has_check": c.cfg.owners.contains(&email) || d.people.get(&email).map(|p| p.verified || p.gold).unwrap_or(false),
        "gold_given": d.people.get(&email).map(|p| p.gold).unwrap_or(false),
        "hide_check": d.people.get(&email).map(|p| p.hide_check).unwrap_or(false),
        "waiting": if c.is_staff(&d, &email) { d.access.values().filter(|a| a.status == "pending").count() } else { 0 },
        "moderator": !c.cfg.owners.contains(&email) && d.people.get(&email).map(|p| p.moderator).unwrap_or(false),
        "handles": handles(&d, everyone.clone()),
        "verified": checks(&d, &c.cfg.owners, everyone.clone()),
        "gold": golds(&d, everyone.clone()),
        "badges": badges(&d, &c.cfg.owners, everyone.clone()),
        "since": d.people.get(&email).map(|p| p.first_seen),
        "storage": { "used": usage(&d).get(&email).copied().unwrap_or(0), "quota": c.quota(&d, &email) },
        "owner": c.cfg.owners.contains(&email),
        "demo": c.cfg.demo,
        "kofi": kofi(),
        "share": c.has_share() && c.cfg.owners.contains(&email),
        "public_url": c.cfg.public_url,
        "projects": projects,
        "together": together,
        "avatars": avatars(&d, everyone.clone()),
        "avatar": d.people.get(&email).filter(|p| !p.avatar.is_empty()).map(|p| avatar_url(&p.avatar)),
        "names": names(&d, everyone),
    }))
    .into_response()
}

/// Someone's profile as seen by me: only the projects we share.
async fn person(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(other): UrlPath<String>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let other = match resolve_who(&d, &other) {
        Ok(e) => e,
        Err(m) => return err(StatusCode::NOT_FOUND, &m),
    };
    let shared: Vec<_> = d.projects.values().filter(|p| is_member(p, &email) && is_member(p, &other)).map(summary).collect();
    if shared.is_empty() && other != email {
        return err(StatusCode::NOT_FOUND, "You haven't worked on anything together yet");
    }
    let p = d.people.get(&other);
    Json(json!({
        "ok": true,
        "email": other,
        "name": p.map(|p| p.shown()).unwrap_or_else(|| other.split('@').next().unwrap_or("").to_string()),
        "username": p.map(|p| p.username.clone()).unwrap_or_default(),
        "verified": (c.cfg.owners.contains(&other) || p.map(|p| p.verified).unwrap_or(false)) && !p.map(|p| p.hide_check).unwrap_or(false),
        "gold": p.map(|p| p.gold && !p.hide_check).unwrap_or(false),
        "gold_given": p.map(|p| p.gold).unwrap_or(false),
        "badges": badge_list(&c.cfg.owners, &other, p),
        "vip_given": p.map(|p| p.vip).unwrap_or(false),
        "donator": p.map(|p| p.donator).unwrap_or(false),
        "moderator": p.map(|p| p.moderator).unwrap_or(false),
        "discord": p.map(|p| p.discord_name.clone()).unwrap_or_default(),
        "avatar": p.filter(|p| !p.avatar.is_empty()).map(|p| avatar_url(&p.avatar)),
        "can_verify": c.is_staff(&d, &email) && !c.cfg.owners.contains(&other),
        "can_badge": c.cfg.owners.contains(&email),
        "since": p.map(|p| p.first_seen),
        "last_seen": p.map(|p| p.last_seen),
        "projects": shared,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct VerifyBody {
    verified: bool,
    /// true = close friend; false/absent = plain check
    #[serde(default)]
    gold: bool,
    /// VIP diamond (yellow)
    #[serde(default)]
    vip: bool,
    /// role badges; absent = leave as they are
    donator: Option<bool>,
    moderator: Option<bool>,
}

/// Owners give or take someone's blue or gold check.
async fn set_verified(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(who): UrlPath<String>, Json(b): Json<VerifyBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    if !c.is_staff(&d, &email) {
        return err(StatusCode::FORBIDDEN, "Only the owner and moderators can give checks");
    }
    let who = match resolve_who(&d, &who) {
        Ok(e) => e,
        Err(m) => return err(StatusCode::NOT_FOUND, &m),
    };
    let owner = c.cfg.owners.contains(&email);
    if !owner {
        // moderators: only the plain check, only for people who aren't staff or special
        let special = d.people.get(&who).map(|p| p.gold || p.vip || p.moderator || p.donator).unwrap_or(false);
        if b.gold || b.vip || b.donator.is_some() || b.moderator.is_some() || special || c.cfg.owners.contains(&who) {
            return err(StatusCode::FORBIDDEN, "Moderators can give or take the plain check; ask the owner for the other badges");
        }
    }
    let Some(p) = d.people.get_mut(&who) else {
        return err(StatusCode::NOT_FOUND, "They haven't signed in to Crate yet");
    };
    p.verified = b.verified || b.gold || b.vip;
    p.gold = b.gold;
    p.vip = b.vip;
    if let Some(x) = b.donator {
        p.donator = x;
    }
    if let Some(x) = b.moderator {
        p.moderator = x;
    }
    let (dn, md) = (p.donator, p.moderator);
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    let kind = if b.vip { "VIP" } else if b.gold { "close friend" } else { "plain" };
    log(format!("{email} {} the {kind} check for {who} (donator {dn}, mod {md})", if b.verified || b.gold || b.vip { "gave" } else { "removed" }));
    Json(json!({ "ok": true, "verified": b.verified || b.gold || b.vip, "gold": b.gold, "vip": b.vip, "donator": dn, "moderator": md })).into_response()
}

#[derive(Deserialize)]
struct UsernameBody {
    username: String,
}

async fn set_username(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<UsernameBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let u = match clean_username(&b.username) {
        Ok(u) => u,
        Err(m) => return err(StatusCode::BAD_REQUEST, m),
    };
    let mut d = c.data.write().await;
    if username_taken(&d, &u, &email) {
        return err(StatusCode::CONFLICT, &format!("@{u} is already taken"));
    }
    let Some(p) = d.people.get_mut(&email) else {
        return err(StatusCode::UNAUTHORIZED, "Sign in again");
    };
    p.username = u.clone();
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} is now @{u}"));
    Json(json!({ "ok": true, "username": u })).into_response()
}

#[derive(Deserialize)]
struct NewProject {
    name: String,
    #[serde(default)]
    members: Vec<String>,
}

async fn create_project(State(c): State<SharedCollab>, headers: HeaderMap, Json(b): Json<NewProject>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let name = b.name.trim().chars().take(100).collect::<String>();
    if name.is_empty() {
        return err(StatusCode::BAD_REQUEST, "Give the project a name");
    }
    let mut d = c.data.write().await;
    let mut members = Vec::new();
    for m in b.members.iter().filter(|m| !m.trim().is_empty()) {
        match resolve_who(&d, m) {
            Ok(e) if e != email => members.push(e),
            Ok(_) => {}
            Err(m) => return err(StatusCode::BAD_REQUEST, &m),
        }
    }
    members.sort();
    members.dedup();
    let p = Project { id: rand_hex(8), name, owner: email, members, created: now(), versions: vec![], requests: vec![], share: None, release: None, share_opts: Default::default() };
    d.projects.insert(p.id.clone(), p.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "project": summary(&p) })).into_response()
}

async fn get_project(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else {
        return err(StatusCode::NOT_FOUND, "Project not found");
    };
    let everyone: Vec<String> = std::iter::once(p.owner.clone()).chain(p.members.clone()).collect();
    Json(json!({ "ok": true, "project": p, "names": names(&d, everyone.clone()), "avatars": avatars(&d, everyone.clone()), "handles": handles(&d, everyone.clone()), "verified": checks(&d, &c.cfg.owners, everyone.clone()), "gold": golds(&d, everyone.clone()), "badges": badges(&d, &c.cfg.owners, everyone), "discord_channel": p.owner == email && d.webhooks.contains_key(&id), "has_discord": d.webhooks.contains_key(&id), "me": email })).into_response()
}

#[derive(Deserialize)]
struct MemberBody {
    email: String,
}

async fn add_member(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<MemberBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let who = match resolve_who(&d, &b.email) {
        Ok(e) => e,
        Err(m) => return err(StatusCode::BAD_REQUEST, &m),
    };
    let Some(p) = d.projects.get_mut(&id).filter(|p| p.owner == email) else {
        return err(StatusCode::FORBIDDEN, "Only the project's owner can add people");
    };
    if !is_member(p, &who) {
        p.members.push(who);
    }
    let s = summary(p);
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "project": s })).into_response()
}

async fn remove_member(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath((id, who)): UrlPath<(String, String)>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let who = who.to_lowercase();
    let mut d = c.data.write().await;
    // the owner removes anyone; members can remove themselves (leave)
    let Some(p) = d.projects.get_mut(&id).filter(|p| p.owner == email || (who == email && is_member(p, &email))) else {
        return err(StatusCode::FORBIDDEN, "Not allowed");
    };
    p.members.retain(|m| *m != who);
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true })).into_response()
}

/// Look inside a project package (.zip): read the first .flp in it (for BPM, plugins, samples)
/// and count the files. Nothing is unpacked to disk.
fn read_package(path: &std::path::Path) -> Result<(Option<FlpInfo>, u32), String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    let mut files = 0u32;
    let mut flp_index = None;
    for i in 0..z.len() {
        let e = z.by_index_raw(i).map_err(|e| e.to_string())?;
        if e.is_dir() {
            continue;
        }
        files += 1;
        let name = e.name().map(|n| n.to_lowercase()).unwrap_or_default();
        if flp_index.is_none() && name.ends_with(".flp") && !name.contains("__macosx") {
            flp_index = Some(i);
        }
    }
    let flp = match flp_index {
        Some(i) => {
            let e = z.by_index(i).map_err(|e| e.to_string())?;
            let mut buf = Vec::new();
            e.take(MAX_PROJECT_FILE as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
            parse_flp(&buf)
        }
        None => None,
    };
    Ok((flp, files))
}

/// Stream an upload to a temp file while hashing; move it into blobs/<sha256>.
/// `keep` = how much of the start to keep in memory (for reading .flp files; 0 for stems,
/// so a 2 GB stem upload never sits in RAM on a small server).
// ------------------------------------------------------------------ chunked uploads
// Cloudflare (free plan) refuses request bodies over 100 MB, so big files (zipped
// packages, stems, bounces) arrive in pieces: PUT /uploads/{id}?offset=… a few times,
// then the normal upload call with ?chunked={id} and no body. The pieces live in
// blobs/.chunk-<who>-<id>; only the same signed-in person can add to or use them.

const CHUNK_MAX: usize = 64 * 1024 * 1024;

fn chunk_path(c: &Collab, email: &str, id: &str) -> Option<PathBuf> {
    if id.len() < 16 || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let who = format!("{:x}", Sha256::digest(email.as_bytes()));
    Some(c.cfg.dir.join("blobs").join(format!(".chunk-{}-{}", &who[..16], id.to_ascii_lowercase())))
}

#[derive(Deserialize)]
struct ChunkQuery {
    offset: u64,
}

async fn upload_chunk(
    State(c): State<SharedCollab>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ChunkQuery>,
    req: Request,
) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let Some(path) = chunk_path(&c, &email, &id) else { return err(StatusCode::BAD_REQUEST, "Bad upload id") };
    let have = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
    if have != q.offset {
        // the browser resumes from where we are
        return (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "Out of step", "size": have }))).into_response();
    }
    if have + content_length(req.headers()) > MAX_PACKAGE as u64 {
        let _ = tokio::fs::remove_file(&path).await;
        return err(StatusCode::PAYLOAD_TOO_LARGE, "File is too big");
    }
    if let Some((_, free)) = disk_space(&c.cfg.dir) {
        if free < DISK_RESERVE + content_length(req.headers()) {
            return err(StatusCode::INSUFFICIENT_STORAGE, "The server's disk is full. Tell the server owner.");
        }
    }
    let mut f = match tokio::fs::OpenOptions::new().create(true).append(true).open(&path).await {
        Ok(f) => f,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let mut got = 0usize;
    let mut stream = req.into_body().into_data_stream();
    while let Some(ch) = stream.next().await {
        let Ok(ch) = ch else {
            // drop the half piece so the browser can send it again from `have`
            drop(f);
            if let Ok(f2) = tokio::fs::OpenOptions::new().write(true).open(&path).await {
                let _ = f2.set_len(have).await;
            }
            return err(StatusCode::BAD_REQUEST, "Piece broke off; it will be sent again");
        };
        got += ch.len();
        if got > CHUNK_MAX {
            drop(f);
            if let Ok(f2) = tokio::fs::OpenOptions::new().write(true).open(&path).await {
                let _ = f2.set_len(have).await;
            }
            return err(StatusCode::PAYLOAD_TOO_LARGE, "Piece too big");
        }
        if let Err(e) = f.write_all(&ch).await {
            return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
    }
    f.flush().await.ok();
    Json(json!({ "ok": true, "size": have + got as u64, "rate_bps": c.cfg.transfer_bps })).into_response()
}

/// The body of an upload call: the request itself, or the pieces sent before (?chunked=id).
/// Returns the body and how many bytes it is (for the storage check).
async fn take_body(c: &Collab, email: &str, chunked: &str, req: Request) -> Result<(Body, u64), Response> {
    if chunked.is_empty() {
        let n = content_length(req.headers());
        return Ok((req.into_body(), n));
    }
    let path = chunk_path(c, email, chunked).ok_or_else(|| err(StatusCode::BAD_REQUEST, "Bad upload id"))?;
    let f = tokio::fs::File::open(&path).await.map_err(|_| err(StatusCode::NOT_FOUND, "Upload not found; try again"))?;
    let n = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    // unlink now: the open handle keeps reading, and nothing is left behind if this fails
    let _ = tokio::fs::remove_file(&path).await;
    Ok((Body::from_stream(tokio_util::io::ReaderStream::new(f)), n))
}

async fn store_upload(c: &Collab, body: Body, limit: usize, keep: usize) -> Result<(String, u64, Vec<u8>), Response> {
    let tmp = c.cfg.dir.join("blobs").join(format!(".up-{}", rand_hex(6)));
    let mut f = tokio::fs::File::create(&tmp).await.map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut size = 0usize;
    let mut head = Vec::new(); // first 64 MB kept for parsing project files
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(ch) => ch,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(err(StatusCode::BAD_REQUEST, &format!("Upload broke off: {e}")));
            }
        };
        size += chunk.len();
        if size > limit {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "File is too big"));
        }
        hasher.update(&chunk);
        if head.len() < keep {
            head.extend_from_slice(&chunk);
        }
        f.write_all(&chunk).await.map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    }
    f.flush().await.ok();
    drop(f);
    if size == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err(StatusCode::BAD_REQUEST, "Empty file"));
    }
    let hash = format!("{:x}", hasher.finalize());
    let dest = c.blob(&hash);
    if dest.exists() {
        let _ = tokio::fs::remove_file(&tmp).await;
    } else {
        tokio::fs::rename(&tmp, &dest).await.map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    }
    Ok((hash, size as u64, head))
}

#[derive(Deserialize)]
struct UploadQuery {
    #[serde(default)]
    file: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    name: String,
    /// pieces sent before with PUT /uploads/{id}
    #[serde(default)]
    chunked: String,
}

fn clean_name(s: &str, fallback: &str) -> String {
    let n: String = s.chars().filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c)).take(150).collect();
    let n = n.trim().to_string();
    if n.is_empty() {
        fallback.to_string()
    } else {
        n
    }
}

async fn upload_version(
    State(c): State<SharedCollab>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<UploadQuery>,
    req: Request,
) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let (body, incoming) = match take_body(&c, &email, &q.chunked, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
        if let Err(r) = c.check_room(&d, &p.owner, &email, incoming) {
            return r;
        }
    }
    let file = clean_name(&q.file, "project.flp");
    let is_zip = file.to_lowercase().ends_with(".zip");
    let (limit, keep) = if is_zip { (MAX_PACKAGE, 0) } else { (MAX_PROJECT_FILE, 64 * 1024 * 1024) };
    let (hash, size, head) = match store_upload(&c, body, limit, keep).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let (flp, package) = if is_zip {
        let path = c.blob(&hash);
        match tokio::task::spawn_blocking(move || read_package(&path)).await {
            Ok(Ok((flp, n))) => (flp, Some(n)),
            Ok(Err(e)) => {
                // don't keep a broken upload around (unless another version is the same file)
                if !referenced(&*c.data.read().await).contains_key(&hash) {
                    let _ = tokio::fs::remove_file(c.blob(&hash)).await;
                }
                return err(StatusCode::BAD_REQUEST, &format!("That .zip can't be read: {e}"));
            }
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    } else if file.to_lowercase().ends_with(".flp") {
        (parse_flp(&head), None)
    } else {
        (None, None)
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let n = p.versions.iter().map(|v| v.n).max().unwrap_or(0) + 1;
    let v = Version { n, by: email.clone(), at: now(), file, size, hash, note: q.note.trim().chars().take(300).collect(), flp, package, audio: None, stems: vec![] };
    p.versions.push(v.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} uploaded v{n} to project {id}"));
    let who = d.people.get(&email).map(|p| p.shown()).unwrap_or_else(|| email.clone());
    c.notify(&d, &id, format!("{who} uploaded v{n}"), if v.note.is_empty() { v.file.clone() } else { format!("“{}”\n{}", v.note, v.file) });
    Json(json!({ "ok": true, "version": v })).into_response()
}

// ------------------------------------------------------------------ playback

#[derive(Deserialize)]
struct AudioQuery {
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration: f64,
    /// waveform bars as hex (2 chars per bar)
    #[serde(default)]
    peaks: String,
    #[serde(default)]
    chunked: String,
}

/// Any member adds (or replaces) the bounce of a version.
async fn upload_audio(
    State(c): State<SharedCollab>,
    UrlPath((id, n)): UrlPath<(String, u32)>,
    Query(q): Query<AudioQuery>,
    req: Request,
) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let name = clean_name(&q.name, "bounce.mp3");
    if audio_mime(&name).is_none() {
        return err(StatusCode::BAD_REQUEST, "Use an audio file: mp3, wav, flac, m4a, ogg or aiff");
    }
    let (body, incoming) = match take_body(&c, &email, &q.chunked, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email) && p.versions.iter().any(|v| v.n == n)) else {
            return err(StatusCode::NOT_FOUND, "Version not found");
        };
        if let Err(r) = c.check_room(&d, &p.owner, &email, incoming) {
            return r;
        }
    }
    let (hash, size, _) = match store_upload(&c, body, MAX_AUDIO, 0).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    c.warm(&hash); // people will play it soon: keep a local copy right away
    c.measure_later(&hash, &name);
    let peaks: Vec<u8> = (0..q.peaks.len() / 2)
        .take(400)
        .filter_map(|i| q.peaks.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect();
    let duration = if q.duration.is_finite() && q.duration > 0.0 { q.duration.min(86400.0) } else { 0.0 };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let Some(v) = p.versions.iter_mut().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "Version not found") };
    let audio = Audio { name, by: email.clone(), at: now(), size, hash, duration, peaks, lufs: None };
    v.audio = Some(audio.clone());
    let title = format!("{} added a bounce to v{n} 🎧", d.people.get(&email).map(|x| x.shown()).unwrap_or_else(|| email.clone()));
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    c.notify(&d, &id, title, "Press play on the project page.".into());
    Json(json!({ "ok": true, "audio": audio })).into_response()
}

/// Whoever added it, the version's author or the project owner removes a bounce.
async fn delete_audio(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath((id, n)): UrlPath<(String, u32)>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let owner = p.owner == email;
    let Some(v) = p.versions.iter_mut().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "Version not found") };
    let allowed = owner || v.by == email || v.audio.as_ref().map(|a| a.by == email).unwrap_or(false);
    if !allowed {
        return err(StatusCode::FORBIDDEN, "Only whoever added it, the version's author or the owner can remove the bounce");
    }
    v.audio = None;
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct PlayBody {
    hash: String,
    /// a download link (any file of the project, saved under `name`) instead of a play link
    #[serde(default)]
    download: bool,
    #[serde(default)]
    name: String,
    /// download the final master with the release info written into the file as tags
    #[serde(default)]
    tagged: bool,
}

/// Play links stay the same for a whole day (expiry rounded to the next midnight + 1 day),
/// so the browser's cache can reuse a bounce or stem instead of downloading it again.
fn link_expiry() -> u64 {
    (now() / 86400 + 2) * 86400
}

/// A link the <audio> tag can play (it can't send our sign-in header): signed, for one
/// file, valid 12 hours. Only for files of a project you're in: bounces and stems.
async fn play_url(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<PlayBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let name = p
        .versions
        .iter()
        .filter_map(|v| v.audio.as_ref())
        .find(|a| a.hash == b.hash)
        .map(|a| a.name.clone())
        .or_else(|| p.requests.iter().flat_map(|r| r.stems.iter()).find(|s| s.hash == b.hash).map(|s| s.name.clone()))
        .or_else(|| p.versions.iter().flat_map(|v| v.stems.iter()).find(|s| s.hash == b.hash).map(|s| s.name.clone()))
        .or_else(|| if b.download { p.versions.iter().find(|v| v.hash == b.hash).map(|v| v.file.clone()) } else { None });
    let Some(name) = name else { return err(StatusCode::NOT_FOUND, "Nothing to play") };
    if b.tagged {
        // only a bounce on a version of this project, with tags from its release info
        if !p.versions.iter().any(|v| v.audio.as_ref().map(|a| a.hash == b.hash).unwrap_or(false)) {
            return err(StatusCode::BAD_REQUEST, "Only a version's bounce can be downloaded with tags");
        }
        let exp = link_expiry();
        let ext = name.rsplit('.').next().unwrap_or("wav").to_lowercase();
        let title = p.release.as_ref().map(|r| r.title.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| p.name.clone());
        let artists = p.release.as_ref().map(|r| r.artists.trim().to_string()).unwrap_or_default();
        let base = if artists.is_empty() { title } else { format!("{artists} - {title}") };
        let n64 = B64.encode(clean_name(&format!("{base}.{ext}"), &name));
        let payload = format!("tag.{id}.{}.{exp}.{n64}", b.hash);
        let url = format!("/collab/api/release/{id}/{}?e={exp}&n={n64}&s={}", b.hash, c.sign(&payload));
        return Json(json!({ "ok": true, "url": url, "expires": exp })).into_response();
    }
    let (mime, dl_name) = if b.download {
        ("application/octet-stream", clean_name(&b.name, &name))
    } else {
        match audio_mime(&name) {
            Some(m) => (m, String::new()),
            None => return err(StatusCode::BAD_REQUEST, "That file isn't audio the browser can play"),
        }
    };
    let exp = link_expiry();
    let (m64, n64) = (B64.encode(mime), B64.encode(&dl_name));
    let payload = format!("play.{}.{exp}.{m64}.{n64}", b.hash);
    let url = format!("/collab/api/play/{}?e={exp}&m={m64}&n={n64}&s={}", b.hash, c.sign(&payload));
    Json(json!({ "ok": true, "url": url, "expires": exp })).into_response()
}

#[derive(Deserialize)]
struct PlayQuery {
    e: u64,
    m: String,
    #[serde(default)]
    n: String,
    s: String,
}

/// Streams a file for the player, with Range support (seeking; Safari needs it).
async fn play(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(hash): UrlPath<String>, Query(q): Query<PlayQuery>) -> Response {
    let expected = c.sign(&format!("play.{hash}.{}.{}.{}", q.e, q.m, q.n));
    if q.e < now() || expected.len() != q.s.len() || expected.bytes().zip(q.s.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) != 0 {
        return err(StatusCode::FORBIDDEN, "This play link has expired. Reload the page.");
    }
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return err(StatusCode::NOT_FOUND, "Not found");
    }
    let mime = B64.decode(&q.m).ok().and_then(|m| String::from_utf8(m).ok()).unwrap_or_else(|| "audio/mpeg".into());
    // files are stored by their hash, so they never change: the browser may keep them
    let etag = format!("\"{hash}\"");
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(|v| v.contains(&hash)).unwrap_or(false) {
        return Response::builder().status(StatusCode::NOT_MODIFIED).header(header::ETAG, etag).body(Body::empty()).unwrap();
    }
    // local copy if we have one; otherwise read from the storage and make a local copy for next time
    let (path, source) = match c.cached(&hash) {
        Some(p) => (p, "cache"),
        None => {
            c.warm(&hash);
            (c.blob(&hash), "storage")
        }
    };
    let Ok(mut f) = tokio::fs::File::open(&path).await else { return err(StatusCode::NOT_FOUND, "File is missing on the server") };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let download = B64.decode(&q.n).map(|n| !n.is_empty()).unwrap_or(false);
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| parse_range(v, len));
    let (start, end, status) = match range {
        Some((a, b)) => (a, b, StatusCode::PARTIAL_CONTENT),
        None => (0, len.saturating_sub(1), StatusCode::OK),
    };
    if len == 0 || start > end {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{len}"))
            .body(Body::empty())
            .unwrap();
    }
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    if f.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "Can't read the file");
    }
    // playback: its own lane, and the first 2 MB go out at full speed so it starts at once;
    // downloads share the download lane. Big reads (1 MB) so network storage isn't asked 64 KB at a time.
    let (lane, free) = if download { (c.lane.clone(), 0) } else { (c.play_lane.clone(), 2 * 1024 * 1024) };
    let body = Body::from_stream(paced_after(tokio_util::io::ReaderStream::with_capacity(f.take(end - start + 1), 1024 * 1024), c.cfg.transfer_bps, lane, free));
    let mut r = Response::builder()
        .status(status)
        .header("x-crate-source", source)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, end - start + 1)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "private, max-age=86400, immutable");
    if status == StatusCode::PARTIAL_CONTENT {
        r = r.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    // download link: save as the given name (the browser can pause/resume it with Range)
    if let Some(name) = B64.decode(&q.n).ok().and_then(|n| String::from_utf8(n).ok()).filter(|n| !n.is_empty()) {
        let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()[]".contains(c) { c } else { '_' }).collect();
        let utf8: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        r = r.header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{utf8}"));
    }
    r.body(body).unwrap()
}

#[derive(Deserialize)]
struct TagQuery {
    e: u64,
    n: String,
    s: String,
}

/// The final master with the release info baked in: title, artists, label, date, ISRC,
/// UPC, genre, BPM, key, credits and the cover art. Tags go into a copy, never the original.
async fn release_download(State(c): State<SharedCollab>, UrlPath((id, hash)): UrlPath<(String, String)>, Query(q): Query<TagQuery>) -> Response {
    let expected = c.sign(&format!("tag.{id}.{hash}.{}.{}", q.e, q.n));
    if q.e < now() || expected.len() != q.s.len() || expected.bytes().zip(q.s.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) != 0 {
        return err(StatusCode::FORBIDDEN, "This download link has expired. Reload the page.");
    }
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return err(StatusCode::NOT_FOUND, "Not found");
    }
    let (release, pname) = {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
        (p.release.clone().unwrap_or_default(), p.name.clone())
    };
    let name = B64.decode(&q.n).ok().and_then(|n| String::from_utf8(n).ok()).unwrap_or_else(|| "master.wav".into());
    let ext = name.rsplit('.').next().unwrap_or("wav").to_lowercase();
    let tmpdir = c.cfg.dir.join("tmp");
    let _ = tokio::fs::create_dir_all(&tmpdir).await;
    let tmp = tmpdir.join(format!("tag-{}.{ext}", rand_hex(8)));
    if let Err(e) = tokio::fs::copy(c.blob(&hash), &tmp).await {
        return err(StatusCode::NOT_FOUND, &format!("File is missing on the server ({e})"));
    }
    let cover = match release.cover.as_deref() {
        Some(h) => tokio::fs::read(c.blob(h)).await.ok(),
        None => None,
    };
    let path = tmp.clone();
    let tagged = tokio::task::spawn_blocking(move || write_release_tags(&path, &release, &pname, cover)).await;
    if let Ok(Err(e)) | Err(e) = tagged.map_err(|e| e.to_string()) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Couldn't write the tags: {e}"));
    }
    let Ok(f) = tokio::fs::File::open(&tmp).await else { return err(StatusCode::INTERNAL_SERVER_ERROR, "Can't read the file") };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    // the open file stays readable after the name is gone, so nothing is left behind
    let _ = tokio::fs::remove_file(&tmp).await;
    let body = Body::from_stream(paced(tokio_util::io::ReaderStream::with_capacity(f, 64 * 1024), c.cfg.transfer_bps, c.lane.clone()));
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()[]".contains(c) { c } else { '_' }).collect();
    let utf8: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, len)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{utf8}"))
        .body(body)
        .unwrap()
}

/// Write the release info into an audio file as tags (ID3v2 for WAV/AIFF/MP3, Vorbis comments
/// for FLAC/OGG, MP4 atoms for M4A), with the cover as front-cover picture.
fn write_release_tags(path: &std::path::Path, r: &Release, project: &str, cover: Option<Vec<u8>>) -> Result<(), String> {
    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Accessor, ItemKey, Tag, TagType};
    let mut file = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let ft = file.file_type();
    // WAV's own tag (RIFF INFO) can't hold a cover or ISRC well: use ID3v2 there, like most stores
    let tt = if ft.supports_tag_type(TagType::Id3v2) && matches!(file.primary_tag_type(), TagType::RiffInfo | TagType::AiffText) {
        TagType::Id3v2
    } else {
        file.primary_tag_type()
    };
    if file.tag(tt).is_none() {
        file.insert_tag(Tag::new(tt));
    }
    let tag = file.tag_mut(tt).ok_or("no tag")?;
    let title = if r.title.trim().is_empty() { project.to_string() } else { r.title.trim().to_string() };
    tag.set_title(title.clone());
    tag.set_album(title);
    let set = |tag: &mut Tag, k: ItemKey, v: &str| {
        let v = v.trim();
        if !v.is_empty() {
            tag.insert_text(k, v.to_string());
        }
    };
    if !r.artists.trim().is_empty() {
        tag.set_artist(r.artists.trim().to_string());
        set(tag, ItemKey::AlbumArtist, &r.artists);
    }
    if !r.genre.trim().is_empty() {
        tag.set_genre(r.genre.trim().to_string());
    }
    set(tag, ItemKey::Label, &r.label);
    set(tag, ItemKey::Isrc, &r.isrc);
    set(tag, ItemKey::Barcode, &r.upc);
    set(tag, ItemKey::Bpm, &r.bpm);
    set(tag, ItemKey::InitialKey, &r.key);
    set(tag, ItemKey::RecordingDate, &r.date);
    set(tag, ItemKey::MixEngineer, &r.mastered_by);
    if let Some(y) = r.date.get(0..4).and_then(|y| y.parse::<u32>().ok()) {
        tag.set_year(y);
    }
    if !r.credits.trim().is_empty() {
        tag.set_comment(r.credits.trim().to_string());
    }
    if let Some(img) = cover {
        let mime = if img.starts_with(&[0x89, b'P', b'N', b'G']) { MimeType::Png } else { MimeType::Jpeg };
        if !img.starts_with(b"RIFF") {
            // (WebP covers aren't allowed in most tag formats; those are left out)
            tag.push_picture(Picture::new_unchecked(PictureType::CoverFront, Some(mime), None, img));
        }
    }
    file.save_to_path(path, WriteOptions::default()).map_err(|e| e.to_string())
}

/// Hands out a file stream so that all big transfers together stay under `bps` bytes per
/// second (0 = no limit): each piece books its slot on the shared lane and waits for it.
/// Several downloads at once take turns piece by piece instead of each grabbing the line.
fn paced<S>(s: S, bps: u64, lane: Arc<std::sync::Mutex<std::time::Instant>>) -> impl futures_util::Stream<Item = S::Item>
where
    S: futures_util::Stream<Item = std::io::Result<axum::body::Bytes>>,
{
    paced_after(s, bps, lane, 0)
}

/// Like `paced`, but the first `free` bytes go out unthrottled (a quick start for playback).
fn paced_after<S>(s: S, bps: u64, lane: Arc<std::sync::Mutex<std::time::Instant>>, free: u64) -> impl futures_util::Stream<Item = S::Item>
where
    S: futures_util::Stream<Item = std::io::Result<axum::body::Bytes>>,
{
    let sent = Arc::new(std::sync::atomic::AtomicU64::new(0));
    s.then(move |chunk| {
        let lane = lane.clone();
        let sent = sent.clone();
        async move {
            let n = chunk.as_ref().map(|b| b.len() as u64).unwrap_or(0);
            let before = sent.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            if bps > 0 && before >= free {
                if let Ok(b) = &chunk {
                    let cost = Duration::from_secs_f64(b.len() as f64 / bps as f64);
                    let start = {
                        let mut next = lane.lock().unwrap();
                        let start = (*next).max(std::time::Instant::now());
                        *next = start + cost;
                        start
                    };
                    let wait = start.saturating_duration_since(std::time::Instant::now());
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                }
            }
            chunk
        }
    })
}

/// Delete the least recently used cached files until the cache is under `max` bytes.
fn trim_cache(dir: &std::path::Path, max: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| e.metadata().ok().map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path())))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= max {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// "bytes=a-b" / "bytes=a-" / "bytes=-n" → inclusive (start, end), clamped to the file.
fn parse_range(v: &str, len: u64) -> Option<(u64, u64)> {
    let r = v.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = r.split_once('-')?;
    if len == 0 {
        return None;
    }
    let last = len - 1;
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        return Some((len.saturating_sub(n), last));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { last } else { b.parse::<u64>().ok()?.min(last) };
    Some((start, end))
}

// ------------------------------------------------------------------ public project links

#[derive(Deserialize)]
struct PublicBody {
    on: bool,
}

/// The owner turns the public link on (a fresh unguessable token) or off.
async fn set_share(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<PublicBody>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    if p.owner != email {
        return err(StatusCode::FORBIDDEN, "Only the project's owner can make a public link");
    }
    p.share = if b.on { Some(rand_hex(16)) } else { None };
    p.share_opts = ShareOpts::default();
    let share = p.share.clone();
    d.share_pw.remove(&id);
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} {} the public link of {id}", if share.is_some() { "made" } else { "removed" }));
    Json(json!({ "ok": true, "share": share })).into_response()
}

/// Public link settings. The password itself is kept apart (Data.share_pw), never sent out.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
struct ShareOpts {
    /// a password is needed to open the link
    #[serde(default)]
    locked: bool,
    /// listeners may download the bounces
    #[serde(default)]
    downloads: bool,
    /// the link shows only the newest version
    #[serde(default)]
    newest: bool,
    /// the link stops working after this time (unix seconds)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires: Option<u64>,
}


impl ShareOpts {
    fn is_default(&self) -> bool {
        *self == ShareOpts::default()
    }
}


/// Someone played or downloaded a bounce through the public link (no names: a daily-changing
/// anonymous visitor id, the version, and the country Cloudflare reports).
#[derive(Serialize, Deserialize, Clone)]
struct Listen {
    at: u64,
    kind: String,
    n: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    country: String,
    visitor: String,
}


#[derive(Deserialize)]
struct ShareSettingsBody {
    /// None = keep the password as it is, "" = no password, anything else = the new password
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    downloads: bool,
    #[serde(default)]
    newest: bool,
    /// unix seconds, or None/0 = never
    #[serde(default)]
    expires: Option<u64>,
}


fn pw_hash(salt: &str, pw: &str) -> String {
    format!(
        "{salt}${:x}",
        Sha256::digest(format!("{salt}:{pw}").as_bytes())
    )
}


/// The owner sets the public link's password, downloads and expiry.
async fn set_share_settings(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<ShareSettingsBody>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else {
        return err(StatusCode::NOT_FOUND, "Project not found");
    };
    if p.owner != email {
        return err(
            StatusCode::FORBIDDEN,
            "Only the project's owner can change the public link",
        );
    }
    if p.share.is_none() {
        return err(StatusCode::BAD_REQUEST, "Make a public link first");
    }
    let expires = b.expires.filter(|&e| e > 0);
    if expires.map(|e| e <= now()).unwrap_or(false) {
        return err(StatusCode::BAD_REQUEST, "Pick a date in the future");
    }
    p.share_opts.downloads = b.downloads;
    p.share_opts.newest = b.newest;
    p.share_opts.expires = expires;
    match b.password.as_deref().map(str::trim) {
        None => {}
        Some("") => {
            p.share_opts.locked = false;
            d.share_pw.remove(&id);
        }
        Some(pw) if pw.chars().count() < 4 || pw.len() > 200 => {
            return err(
                StatusCode::BAD_REQUEST,
                "Use a password of at least 4 characters",
            )
        }
        Some(pw) => {
            p.share_opts.locked = true;
            let h = pw_hash(&rand_hex(8), pw);
            d.share_pw.insert(id.clone(), h);
        }
    }
    let opts = d.projects[&id].share_opts.clone();
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "share_opts": opts })).into_response()
}


#[derive(Deserialize)]
struct UnlockBody {
    password: String,
}


/// Type the password of a locked public link: get the key to send along (x-share-key).
async fn public_unlock(
    State(c): State<SharedCollab>,
    UrlPath(token): UrlPath<String>,
    Json(b): Json<UnlockBody>,
) -> Response {
    // slow down guessing: at most 10 tries per link per 10 minutes
    {
        let mut t = c.unlock_tries.lock().unwrap();
        let e = t.entry(token.clone()).or_insert((0, now()));
        if now() - e.1 > 600 {
            *e = (0, now());
        }
        e.0 += 1;
        if e.0 > 10 {
            return err(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many tries. Wait 10 minutes.",
            );
        }
    }
    let d = c.data.read().await;
    let Some(p) = shared(&d, &token) else {
        return err(StatusCode::NOT_FOUND, "This link doesn't work (anymore)");
    };
    let Some(stored) = d.share_pw.get(&p.id) else {
        return Json(json!({ "ok": true, "key": "" })).into_response();
    };
    let salt = stored.split('$').next().unwrap_or("");
    if pw_hash(salt, b.password.trim()) != *stored {
        return err(StatusCode::FORBIDDEN, "Wrong password");
    }
    Json(json!({ "ok": true, "key": c.share_key(&token, stored) })).into_response()
}


#[derive(Deserialize)]
struct PublicDlBody {
    hash: String,
}


/// Download a bounce through the public link, if the owner allows downloads.
async fn public_download(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath(token): UrlPath<String>,
    Json(b): Json<PublicDlBody>,
) -> Response {
    let (pid, n, url) = {
        let d = c.data.read().await;
        let p = match c.public_ok(&d, &token, &headers) {
            Ok(p) => p,
            Err(r) => return r,
        };
        if !p.share_opts.downloads {
            return err(StatusCode::FORBIDDEN, "Downloads are off for this link");
        }
        let Some((v, a)) = public_versions(p).into_iter().find_map(|v| {
            v.audio
                .as_ref()
                .filter(|a| a.hash == b.hash)
                .map(|a| (v, a))
        }) else {
            return err(StatusCode::NOT_FOUND, "Nothing to download");
        };
        let exp = now() + 3600;
        let (m64, n64) = (
            B64.encode("application/octet-stream"),
            B64.encode(clean_name(&a.name, "bounce.wav")),
        );
        let payload = format!("play.{}.{exp}.{m64}.{n64}", a.hash);
        (
            p.id.clone(),
            v.n,
            format!(
                "/collab/api/play/{}?e={exp}&m={m64}&n={n64}&s={}",
                a.hash,
                c.sign(&payload)
            ),
        )
    };
    c.note_listen(&pid, "download", n, &headers).await;
    Json(json!({ "ok": true, "url": url })).into_response()
}


/// For members: who listened through the public link (counts, per version, recent, countries).
async fn share_insights(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let d = c.data.read().await;
    let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else {
        return err(StatusCode::NOT_FOUND, "Project not found");
    };
    let list = d.listens.get(&id).cloned().unwrap_or_default();
    let plays = list.iter().filter(|l| l.kind == "play").count();
    let downloads = list.iter().filter(|l| l.kind == "download").count();
    let listeners = list
        .iter()
        .map(|l| l.visitor.clone())
        .collect::<std::collections::HashSet<_>>()
        .len();
    let mut by_version: BTreeMap<u32, usize> = BTreeMap::new();
    let mut countries: BTreeMap<String, usize> = BTreeMap::new();
    for l in &list {
        if l.kind == "play" {
            *by_version.entry(l.n).or_default() += 1;
        }
        if !l.country.is_empty() {
            *countries.entry(l.country.clone()).or_default() += 1;
        }
    }
    let recent: Vec<_> = list
        .iter()
        .rev()
        .take(30)
        .map(|l| json!({ "at": l.at, "kind": l.kind, "n": l.n, "country": l.country }))
        .collect();
    Json(json!({ "ok": true, "plays": plays, "downloads": downloads, "listeners": listeners, "by_version": by_version, "countries": countries, "recent": recent, "share_opts": p.share_opts })).into_response()
}


/// The versions a public link shows: all, or only the newest when the owner chose that.
fn public_versions(p: &Project) -> Vec<&Version> {
    if p.share_opts.newest {
        p.versions.iter().max_by_key(|v| v.n).into_iter().collect()
    } else {
        p.versions.iter().collect()
    }
}


impl Collab {
    /// The key a browser gets after typing the right password (changes when the password does).
    fn share_key(&self, token: &str, pw: &str) -> String {
        self.sign(&format!("sharekey.{token}.{pw}"))
    }

    /// The shared project, if the link works for this request: not expired, and unlocked.
    fn public_ok<'a>(
        &self,
        d: &'a Data,
        token: &str,
        headers: &HeaderMap,
    ) -> Result<&'a Project, Response> {
        let Some(p) = shared(d, token) else {
            return Err(err(
                StatusCode::NOT_FOUND,
                "This link doesn't work (anymore). Ask for a new one.",
            ));
        };
        if p.share_opts.expires.map(|e| e <= now()).unwrap_or(false) {
            return Err(err(
                StatusCode::GONE,
                "This link has expired. Ask for a new one.",
            ));
        }
        if p.share_opts.locked {
            let want = d
                .share_pw
                .get(&p.id)
                .map(|pw| self.share_key(token, pw))
                .unwrap_or_default();
            let got = headers
                .get("x-share-key")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if want.is_empty()
                || want.len() != got.len()
                || want
                    .bytes()
                    .zip(got.bytes())
                    .fold(0, |a, (x, y)| a | (x ^ y))
                    != 0
            {
                return Err((StatusCode::UNAUTHORIZED, Json(json!({ "ok": false, "locked": true, "name": p.name, "error": "This link needs a password" }))).into_response());
            }
        }
        Ok(p)
    }

    /// Note a play or download through the public link (the same visitor playing the same
    /// version again within half an hour counts once).
    async fn note_listen(&self, pid: &str, kind: &str, n: u32, headers: &HeaderMap) {
        let ip = headers
            .get("cf-connecting-ip")
            .or_else(|| headers.get("x-forwarded-for"))
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .unwrap_or("")
            .trim()
            .to_string();
        let ua = headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let day = now() / 86400;
        let visitor = format!(
            "{:x}",
            Sha256::digest(format!("{}|{ip}|{ua}|{day}", self.sign("visitor")).as_bytes())
        )[..10]
            .to_string();
        let country = headers
            .get("cf-ipcountry")
            .and_then(|v| v.to_str().ok())
            .filter(|c| c.len() == 2 && *c != "XX" && *c != "T1")
            .unwrap_or("")
            .to_uppercase();
        let mut d = self.data.write().await;
        let list = d.listens.entry(pid.to_string()).or_default();
        let t = now();
        if list
            .iter()
            .rev()
            .take(200)
            .any(|l| l.visitor == visitor && l.n == n && l.kind == kind && t - l.at < 1800)
        {
            return;
        }
        list.push(Listen {
            at: t,
            kind: kind.into(),
            n,
            country,
            visitor,
        });
        if list.len() > 2000 {
            let cut = list.len() - 2000;
            list.drain(..cut);
        }
        let _ = self.save(&d).await;
    }
}


impl Collab {
    /// Measure a bounce's loudness in the background and store it on every version that uses it.
    fn measure_later(self: &Arc<Self>, hash: &str, name: &str) {
        if !self.measuring.lock().unwrap().insert(hash.to_string()) {
            return;
        }
        let (c, hash, name) = (self.clone(), hash.to_string(), name.to_string());
        tokio::spawn(async move {
            let _turn = c.measure_lane.clone().acquire_owned().await;
            let path = c.cached(&hash).unwrap_or_else(|| c.blob(&hash));
            let t0 = std::time::Instant::now();
            let lufs = tokio::task::spawn_blocking(move || crate::loudness::measure(&path, &name))
                .await
                .ok()
                .flatten();
            if let Some(l) = lufs {
                let mut d = c.data.write().await;
                for a in d
                    .projects
                    .values_mut()
                    .flat_map(|p| p.versions.iter_mut())
                    .filter_map(|v| v.audio.as_mut())
                    .filter(|a| a.hash == hash)
                {
                    a.lufs = Some((l * 10.0).round() / 10.0);
                }
                let _ = c.save(&d).await;
                log(format!(
                    "loudness {l:.1} LUFS measured in {:.1}s",
                    t0.elapsed().as_secs_f32()
                ));
            }
            c.measuring.lock().unwrap().remove(&hash);
        });
    }

    /// Bounces uploaded before loudness was measured: measure them once, one by one.
    pub async fn measure_missing(self: &Arc<Self>) {
        let todo: Vec<(String, String)> = {
            let d = self.data.read().await;
            let mut seen = std::collections::HashSet::new();
            d.projects
                .values()
                .flat_map(|p| p.versions.iter())
                .filter_map(|v| v.audio.as_ref())
                .filter(|a| a.lufs.is_none() && seen.insert(a.hash.clone()))
                .map(|a| (a.hash.clone(), a.name.clone()))
                .collect()
        };
        for (h, n) in todo {
            self.measure_later(&h, &n);
        }
    }
}

fn shared<'a>(d: &'a Data, token: &str) -> Option<&'a Project> {
    if token.len() < 16 {
        return None;
    }
    d.projects.values().find(|p| p.share.as_deref() == Some(token))
}

/// What a teacher or fan sees: names (never emails), versions, notes, plugins and samples,
/// and the bounces to play. No downloads of the project files.
async fn public_project(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(token): UrlPath<String>) -> Response {
    let d = c.data.read().await;
    let p = match c.public_ok(&d, &token, &headers) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let shown = |e: &str| d.people.get(e).map(|x| x.shown()).unwrap_or_else(|| e.split('@').next().unwrap_or("someone").to_string());
    let versions: Vec<_> = public_versions(p)
        .into_iter()
        .map(|v| {
            json!({
                "n": v.n, "by": shown(&v.by), "at": v.at, "note": v.note,
                "file": v.file, "size": v.size, "package": v.package,
                "tempo": v.flp.as_ref().and_then(|f| f.tempo),
                "fl_version": v.flp.as_ref().and_then(|f| f.fl_version.clone()),
                "plugins": v.flp.as_ref().map(|f| f.plugins.clone()).unwrap_or_default(),
                "samples": v.flp.as_ref().map(|f| f.samples.iter().map(|s| s.rsplit(['/', '\\']).next().unwrap_or(s).to_string()).collect::<Vec<_>>()).unwrap_or_default(),
                "audio": v.audio.as_ref().map(|a| json!({ "hash": a.hash, "name": a.name, "duration": a.duration, "peaks": a.peaks, "lufs": a.lufs })),
                "stems": v.stems.iter().map(|a| json!({ "hash": a.hash, "name": a.name, "duration": a.duration, "peaks": a.peaks })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let people: Vec<String> = std::iter::once(&p.owner).chain(p.members.iter()).map(|e| shown(e)).collect();
    Json(json!({ "ok": true, "name": p.name, "owner": shown(&p.owner), "people": people, "versions": versions, "release": p.release, "demo": c.cfg.demo, "kofi": kofi(), "downloads": p.share_opts.downloads, "expires": p.share_opts.expires })).into_response()
}

/// Any member adds a stem to a version (same name again = replaced).
async fn upload_version_stem(
    State(c): State<SharedCollab>,
    UrlPath((id, n)): UrlPath<(String, u32)>,
    Query(q): Query<AudioQuery>,
    req: Request,
) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let name = clean_name(&q.name, "stem.wav");
    if audio_mime(&name).is_none() {
        return err(StatusCode::BAD_REQUEST, "Use an audio file: mp3, wav, flac, m4a, ogg or aiff");
    }
    let (body, incoming) = match take_body(&c, &email, &q.chunked, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
        let Some(v) = p.versions.iter().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "Version not found") };
        if v.stems.len() >= MAX_VERSION_STEMS && !v.stems.iter().any(|s| s.name == name) {
            return err(StatusCode::BAD_REQUEST, "That version already has the maximum number of stems");
        }
        if let Err(r) = c.check_room(&d, &p.owner, &email, incoming) {
            return r;
        }
    }
    let (hash, size, _) = match store_upload(&c, body, MAX_AUDIO, 0).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    c.warm(&hash); // people will play it soon: keep a local copy right away
    let peaks: Vec<u8> = (0..q.peaks.len() / 2)
        .take(400)
        .filter_map(|i| q.peaks.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect();
    let duration = if q.duration.is_finite() && q.duration > 0.0 { q.duration.min(86400.0) } else { 0.0 };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let Some(v) = p.versions.iter_mut().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "Version not found") };
    let stem = Audio { name: name.clone(), by: email.clone(), at: now(), size, hash, duration, peaks, lufs: None };
    v.stems.retain(|s| s.name != name);
    v.stems.push(stem.clone());
    v.stems.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let count = v.stems.len();
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} added stem {name} to {id} v{n} ({count} now)"));
    Json(json!({ "ok": true, "stem": stem, "count": count })).into_response()
}

#[derive(Deserialize)]
struct StemDelQuery {
    #[serde(default)]
    hash: String,
}

/// Remove one stem (hash=…) or all of them (no hash): whoever added it, the version's author or the owner.
async fn delete_version_stems(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath((id, n)): UrlPath<(String, u32)>, Query(q): Query<StemDelQuery>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let owner = p.owner == email;
    let Some(v) = p.versions.iter_mut().find(|v| v.n == n) else { return err(StatusCode::NOT_FOUND, "Version not found") };
    let author = v.by == email;
    let before = v.stems.len();
    v.stems.retain(|s| !((q.hash.is_empty() || s.hash == q.hash) && (owner || author || s.by == email)));
    let removed = before - v.stems.len();
    if removed == 0 {
        return err(StatusCode::FORBIDDEN, "Nothing you can remove there");
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "removed": removed })).into_response()
}

fn image_mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Any member sets the cover art (jpg, png or webp, up to 15 MB). Empty body + DELETE removes it.
async fn set_cover(State(c): State<SharedCollab>, UrlPath(id): UrlPath<String>, req: Request) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    {
        let d = c.data.read().await;
        if !d.projects.get(&id).map(|p| is_member(p, &email)).unwrap_or(false) {
            return err(StatusCode::NOT_FOUND, "Project not found");
        }
    }
    let (hash, _, head) = match store_upload(&c, req.into_body(), MAX_COVER, 16).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if image_mime(&head).is_none() {
        return err(StatusCode::BAD_REQUEST, "Use a JPG, PNG or WebP picture");
    }
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    p.release.get_or_insert_with(Release::default).cover = Some(hash.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} set the cover of {id}"));
    Json(json!({ "ok": true, "cover": hash })).into_response()
}

async fn delete_cover(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    if let Some(r) = p.release.as_mut() {
        r.cover = None;
    }
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true })).into_response()
}

/// Cover pictures by hash. Only hashes that are some project's cover are served, so this
/// can't be used to read other files; <img> tags need no sign-in (public links use it too).
async fn get_cover(State(c): State<SharedCollab>, UrlPath(hash): UrlPath<String>) -> Response {
    let known = {
        let d = c.data.read().await;
        hash.len() == 64 && d.projects.values().any(|p| p.release.as_ref().and_then(|r| r.cover.as_deref()) == Some(hash.as_str()))
    };
    if !known {
        return err(StatusCode::NOT_FOUND, "No such cover");
    }
    let Ok(b) = tokio::fs::read(c.blob(&hash)).await else { return err(StatusCode::NOT_FOUND, "No such cover") };
    let Some(mime) = image_mime(&b) else { return err(StatusCode::NOT_FOUND, "No such cover") };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'")
        .body(Body::from(b))
        .unwrap()
}

/// Any member can fill in the release info.
async fn set_release(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<Release>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let r = match b.clean() {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    if let Some(n) = r.master {
        if !p.versions.iter().any(|v| v.n == n && v.audio.is_some()) {
            return err(StatusCode::BAD_REQUEST, "That version has no bounce to use as the master");
        }
    }
    let mut r = r;
    r.cover = p.release.as_ref().and_then(|x| x.cover.clone());
    p.release = Some(r.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} updated the release info of {id}"));
    Json(json!({ "ok": true, "release": r })).into_response()
}

/// Play link for a bounce of a shared project (no sign-in).
async fn public_play(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath(token): UrlPath<String>,
    Json(b): Json<PlayBody>,
) -> Response {
    let (pid, bounce_of, url, exp) = {
        let d = c.data.read().await;
        let p = match c.public_ok(&d, &token, &headers) {
            Ok(p) => p,
            Err(r) => return r,
        };
        let shown = public_versions(p);
        let Some(a) = shown
            .iter()
            .filter_map(|v| v.audio.as_ref())
            .chain(shown.iter().flat_map(|v| v.stems.iter()))
            .find(|a| a.hash == b.hash)
        else {
            return err(StatusCode::NOT_FOUND, "Nothing to play");
        };
        let Some(mime) = audio_mime(&a.name) else {
            return err(StatusCode::BAD_REQUEST, "Not playable");
        };
        let mut exp = now() + 6 * 3600;
        if let Some(e) = p.share_opts.expires {
            exp = exp.min(e.max(now() + 60));
        }
        let (m64, n64) = (B64.encode(mime), String::new());
        let payload = format!("play.{}.{exp}.{m64}.{n64}", a.hash);
        let url = format!(
            "/collab/api/play/{}?e={exp}&m={m64}&n={n64}&s={}",
            a.hash,
            c.sign(&payload)
        );
        let bounce_of = p
            .versions
            .iter()
            .find(|v| v.audio.as_ref().map(|x| x.hash == b.hash).unwrap_or(false))
            .map(|v| v.n);
        (p.id.clone(), bounce_of, url, exp)
    };
    // count plays of version bounces (not each stem)
    if let Some(n) = bounce_of {
        c.note_listen(&pid, "play", n, &headers).await;
    }
    Json(json!({ "ok": true, "url": url, "expires": exp })).into_response()
}

async fn send_blob(c: &Collab, hash: &str, file_name: &str) -> Response {
    let path = c.blob(hash);
    let Ok(f) = tokio::fs::File::open(&path).await else { return err(StatusCode::NOT_FOUND, "File is missing on the server") };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let body = Body::from_stream(paced(tokio_util::io::ReaderStream::with_capacity(f, 64 * 1024), c.cfg.transfer_bps, c.lane.clone()));
    let plain: String = file_name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()[]".contains(c) { c } else { '_' }).collect();
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, len)
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{plain}\""))
        .body(body)
        .unwrap()
}

async fn download_version(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath((id, n)): UrlPath<(String, u32)>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let (hash, file) = {
        let d = c.data.read().await;
        let Some(v) = d.projects.get(&id).filter(|p| is_member(p, &email)).and_then(|p| p.versions.iter().find(|v| v.n == n)) else {
            return err(StatusCode::NOT_FOUND, "Version not found");
        };
        (v.hash.clone(), v.file.clone())
    };
    send_blob(&c, &hash, &file).await
}

#[derive(Deserialize)]
struct NewRequest {
    version: u32,
    channels: Vec<RequestedChannel>,
    #[serde(default)]
    note: String,
}

async fn create_request(State(c): State<SharedCollab>, headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(b): Json<NewRequest>) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if b.channels.is_empty() {
        return err(StatusCode::BAD_REQUEST, "Pick at least one channel");
    }
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)) else {
        return err(StatusCode::NOT_FOUND, "Project not found");
    };
    if !p.versions.iter().any(|v| v.n == b.version) {
        return err(StatusCode::BAD_REQUEST, "That version doesn't exist");
    }
    let r = StemRequest {
        id: rand_hex(6),
        by: email,
        at: now(),
        version: b.version,
        channels: b.channels.into_iter().take(200).collect(),
        note: b.note.trim().chars().take(500).collect(),
        done: false,
        stems: vec![],
    };
    p.requests.push(r.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    let who = d.people.get(&r.by).map(|p| p.shown()).unwrap_or_else(|| r.by.clone());
    let chans: Vec<String> = r.channels.iter().take(12).map(|ch| ch.name.clone()).collect();
    let many = if r.channels.len() == 1 { "" } else { "s" };
    let note = if r.note.is_empty() { String::new() } else { format!("\n“{}”", r.note) };
    c.notify(&d, &id, format!("{who} asks for {} stem{many} from v{}", r.channels.len(), r.version), format!("{}{note}", chans.join(", ")));
    Json(json!({ "ok": true, "request": r })).into_response()
}

#[derive(Deserialize)]
struct DoneBody {
    done: bool,
}

async fn set_request_done(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath((id, rid)): UrlPath<(String, String)>,
    Json(b): Json<DoneBody>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let mut d = c.data.write().await;
    let Some(r) = d.projects.get_mut(&id).filter(|p| is_member(p, &email)).and_then(|p| p.requests.iter_mut().find(|r| r.id == rid)) else {
        return err(StatusCode::NOT_FOUND, "Request not found");
    };
    r.done = b.done;
    let (ver, n) = (r.version, r.stems.len());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    if b.done {
        let many = if n == 1 { "" } else { "s" };
        c.notify(&d, &id, format!("Stems for v{ver} delivered ✓"), format!("{n} file{many} ready to download"));
    }
    Json(json!({ "ok": true })).into_response()
}

async fn upload_stem(
    State(c): State<SharedCollab>,
    UrlPath((id, rid)): UrlPath<(String, String)>,
    Query(q): Query<UploadQuery>,
    req: Request,
) -> Response {
    let email = match c.user_from(req.headers()).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let (body, incoming) = match take_body(&c, &email, &q.chunked, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    {
        let d = c.data.read().await;
        let Some(p) = d.projects.get(&id).filter(|p| is_member(p, &email) && p.requests.iter().any(|r| r.id == rid)) else {
            return err(StatusCode::NOT_FOUND, "Request not found");
        };
        if let Err(r) = c.check_room(&d, &p.owner, &email, incoming) {
            return r;
        }
    }
    let (hash, size, _) = match store_upload(&c, body, MAX_STEM, 0).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    c.warm(&hash); // people will play it soon: keep a local copy right away
    let mut d = c.data.write().await;
    let Some(r) = d.projects.get_mut(&id).and_then(|p| p.requests.iter_mut().find(|r| r.id == rid)) else {
        return err(StatusCode::NOT_FOUND, "Request not found");
    };
    let stem = Stem { name: clean_name(&q.name, "stem.wav"), by: email, at: now(), size, hash };
    r.stems.push(stem.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    Json(json!({ "ok": true, "stem": stem })).into_response()
}

async fn download_stem(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath((id, rid, hash)): UrlPath<(String, String, String)>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let name = {
        let d = c.data.read().await;
        let Some(s) = d
            .projects
            .get(&id)
            .filter(|p| is_member(p, &email))
            .and_then(|p| p.requests.iter().find(|r| r.id == rid))
            .and_then(|r| r.stems.iter().find(|s| s.hash == hash))
        else {
            return err(StatusCode::NOT_FOUND, "Stem not found");
        };
        s.name.clone()
    };
    send_blob(&c, &hash, &name).await
}

/// Names the public page cycles through in its headline ("Make music together with …").
/// Set CRATE_SITE_NAMES=friends,collaborators,… to change them; read per request so an env change
/// only needs a container restart.
fn site_names() -> Vec<String> {
    let raw = std::env::var("CRATE_SITE_NAMES").unwrap_or_default();
    let names: Vec<String> = raw.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(12).collect();
    if names.is_empty() {
        ["friends", "collaborators", "your team", "clients"].iter().map(|s| s.to_string()).collect()
    } else {
        names
    }
}

// ------------------------------------------------------------------ send from the share

/// Owners only: the projects crate-server found on the share, newest save first.
/// The share's history as the list the page shows (from a ProjectsView, local or remote).
fn share_list(view: &serde_json::Value) -> Vec<serde_json::Value> {
    let empty = vec![];
    let mut list: Vec<serde_json::Value> = view["projects"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|p| {
            // ProjectView flattens the project's fields next to "exists" and "folder"
            let pr = p;
            let versions = pr["versions"].as_array()?;
            if versions.is_empty() {
                return None;
            }
            let path = pr["path"].as_str().unwrap_or("");
            let folder = p["folder"].as_str().unwrap_or("");
            let rel = path.strip_prefix(folder).unwrap_or(path).trim_start_matches(['/', '\\']);
            Some(json!({
                "path": path,
                "name": pr["name"],
                "rel": rel,
                "daw": pr["daw"],
                "exists": p["exists"],
                "last": versions.last().map(|v| v["saved"].clone()),
                "versions": versions.iter().rev().take(30).map(|v| json!({
                    "n": v["n"], "saved": v["saved"], "size": v["size"], "starred": v["starred"], "note": v["note"],
                    "tempo": v["flp"]["tempo"],
                })).collect::<Vec<_>>(),
            }))
        })
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse(p["last"].as_u64().unwrap_or(0)));
    list
}

impl Collab {
    fn has_share(&self) -> bool {
        self.store.is_some() || self.cfg.share_url.is_some()
    }

    /// GET from the home server's history API (offsite mode).
    async fn share_get(&self, path: &str, query: &[(&str, String)], timeout: u64) -> Result<reqwest::Response, String> {
        let base = self.cfg.share_url.as_deref().ok_or("No share configured")?;
        let mut req = self.http.get(format!("{base}/api{path}")).query(query).timeout(Duration::from_secs(timeout));
        if let Some(t) = &self.cfg.share_token {
            req = req.bearer_auth(t);
        }
        let res = req.send().await.map_err(|e| {
            log(format!("home share unreachable: {e}"));
            "Can't reach the home server right now (is the homelab or Tailscale down?)".to_string()
        })?;
        if !res.status().is_success() {
            log(format!("home share answered {}", res.status()));
            return Err(format!("The home server said no ({}). Check CRATE_SHARE_TOKEN.", res.status()));
        }
        Ok(res)
    }
}

async fn share_projects(State(c): State<SharedCollab>, headers: HeaderMap) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if !c.has_share() || !c.cfg.owners.contains(&email) {
        return err(StatusCode::FORBIDDEN, "Only the server's owner can send from the share");
    }
    let view = if let Some(store) = c.store.clone() {
        match tokio::task::spawn_blocking(move || serde_json::to_value(store.lock().unwrap().view())).await {
            Ok(Ok(v)) => v,
            _ => return err(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't read the history"),
        }
    } else {
        match c.share_get("/projects", &[], 20).await {
            Ok(res) => match res.json::<serde_json::Value>().await {
                Ok(v) => v,
                Err(e) => return err(StatusCode::BAD_GATEWAY, &format!("The home server sent something odd: {e}")),
            },
            Err(m) => return err(StatusCode::BAD_GATEWAY, &m),
        }
    };
    Json(json!({ "ok": true, "projects": share_list(&view), "remote": c.store.is_none() })).into_response()
}

#[derive(Deserialize)]
struct FromShare {
    path: String,
    n: u32,
    #[serde(default)]
    note: String,
}

/// Owners only: copy a version from the share's history into a collab project.
/// The copy lives in collab storage, so overwriting the .flp later doesn't change what was sent.
async fn send_from_share(
    State(c): State<SharedCollab>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<FromShare>,
) -> Response {
    let email = match c.user_from(&headers).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    if !c.has_share() || !c.cfg.owners.contains(&email) {
        return err(StatusCode::FORBIDDEN, "Only the server's owner can send from the share");
    }
    if !c.data.read().await.projects.get(&id).map(|p| is_member(p, &email)).unwrap_or(false) {
        return err(StatusCode::NOT_FOUND, "Project not found");
    }
    // (file bytes, note saved with that version, what we know about the .flp)
    let (bytes, sv_note, sv_flp): (Vec<u8>, String, Option<FlpInfo>) = if let Some(store) = c.store.clone() {
        let (path, n) = (b.path.clone(), b.n);
        let read = tokio::task::spawn_blocking(move || {
            let s = store.lock().unwrap();
            let v = s.version(&path, n)?.clone();
            Ok::<_, String>((s.read_version(&path, n)?, v))
        })
        .await;
        match read {
            Ok(Ok((bytes, v))) => (bytes, v.note, v.flp),
            Ok(Err(e)) => return err(StatusCode::NOT_FOUND, &e),
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    } else {
        // offsite: fetch that version from the home server over Tailscale
        let res = match c.share_get("/projects/file", &[("path", b.path.clone()), ("n", b.n.to_string())], 300).await {
            Ok(r) => r,
            Err(m) => return err(StatusCode::BAD_GATEWAY, &m),
        };
        if res.content_length().map_or(false, |l| l as usize > MAX_PROJECT_FILE) {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "That version is too big");
        }
        match res.bytes().await {
            Ok(b) if b.len() <= MAX_PROJECT_FILE => (b.to_vec(), String::new(), None),
            Ok(_) => return err(StatusCode::PAYLOAD_TOO_LARGE, "That version is too big"),
            Err(e) => return err(StatusCode::BAD_GATEWAY, &format!("Download from home broke off: {e}")),
        }
    };
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let dest = c.blob(&hash);
    if !dest.exists() {
        let tmp = c.cfg.dir.join("blobs").join(format!(".share-{}", rand_hex(6)));
        if let Err(e) = tokio::fs::write(&tmp, &bytes).await.and(tokio::fs::rename(&tmp, &dest).await) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
    }
    let file = clean_name(std::path::Path::new(&b.path).file_name().and_then(|f| f.to_str()).unwrap_or(""), "project.flp");
    let note = if b.note.trim().is_empty() { sv_note } else { b.note.trim().to_string() };
    let flp = sv_flp.or_else(|| if file.to_lowercase().ends_with(".flp") { parse_flp(&bytes) } else { None });
    let mut d = c.data.write().await;
    let Some(p) = d.projects.get_mut(&id) else { return err(StatusCode::NOT_FOUND, "Project not found") };
    let vn = p.versions.iter().map(|v| v.n).max().unwrap_or(0) + 1;
    let v = Version { n: vn, by: email.clone(), at: now(), file, size: bytes.len() as u64, hash, note: note.chars().take(300).collect(), flp, package: None, audio: None, stems: vec![] };
    p.versions.push(v.clone());
    if let Err(e) = c.save(&d).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    log(format!("{email} sent share version v{} of {} to project {id} as v{vn}", b.n, b.path));
    Json(json!({ "ok": true, "version": v })).into_response()
}

/// CRATE_KOFI: your Ko-fi page name (ko-fi.com/<name>) for the tip button; unset = no button.
fn kofi() -> Option<String> {
    let v = std::env::var("CRATE_KOFI").ok()?;
    let v = v.trim().trim_start_matches("https://").trim_start_matches("ko-fi.com/").trim_matches('/').to_string();
    (!v.is_empty() && v.len() <= 40 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some(v)
}

async fn health() -> Json<serde_json::Value> {
    let app = std::env::var("DISCORD_CLIENT_ID").ok().filter(|v| !v.trim().is_empty());
    Json(json!({ "ok": true, "app": "crate-collab", "names": site_names(), "discord_app": app, "kofi": kofi() }))
}

/// Routes under /collab. Static pages (index.html, collab.js, collab.css) come from `web_dir`/collab.
pub fn router(c: SharedCollab, web_dir: PathBuf) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/claim", get(claim))
        .route("/me", get(me))
        .route("/me/username", post(set_username))
        .route("/me/name", post(set_name))
        .route("/me/check", post(set_hide_check))
        .route("/me/avatar", post(set_avatar).delete(remove_avatar).layer(DefaultBodyLimit::max(MAX_AVATAR)))
        .route("/avatars/{file}", get(get_avatar))
        .route("/admin/people", get(admin_people).post(admin_set))
        .route("/admin/storage", get(admin_storage))
        .route("/admin/storage/quota", post(admin_quota))
        .route("/admin/storage/cleanup", post(admin_cleanup))
        .route("/me/discord", post(discord_link).delete(discord_unlink))
        .route("/projects/{id}/discord", post(set_webhook))
        .route("/projects/{id}/versions/{n}/discord", post(share_version_discord))
        .route("/contacts", get(contacts).post(save_contact))
        .route("/contacts/{email}", delete(delete_contact))
        .route("/people/{email}", get(person))
        .route("/people/{email}/verified", post(set_verified))
        .route("/projects", post(create_project))
        .route("/projects/{id}", get(get_project))
        .route("/projects/{id}/members", post(add_member))
        .route("/projects/{id}/members/{email}", delete(remove_member))
        .route(
            "/projects/{id}/versions",
            post(upload_version).layer(DefaultBodyLimit::max(MAX_PACKAGE)),
        )
        .route("/projects/{id}/versions/{n}/file", get(download_version))
        .route("/share/projects", get(share_projects))
        .route("/projects/{id}/from-share", post(send_from_share))
        .route("/projects/{id}/requests", post(create_request))
        .route("/projects/{id}/requests/{rid}", post(set_request_done))
        .route(
            "/projects/{id}/requests/{rid}/stems",
            post(upload_stem).layer(DefaultBodyLimit::max(MAX_STEM)),
        )
        .route("/projects/{id}/requests/{rid}/stems/{hash}", get(download_stem))
        .route("/projects/{id}/versions/{n}/audio", post(upload_audio).delete(delete_audio).layer(DefaultBodyLimit::max(MAX_AUDIO)))
        .route("/projects/{id}/play", post(play_url))
        .route("/play/{hash}", get(play))
        .route("/projects/{id}/public", post(set_share))
        .route("/projects/{id}/release", put(set_release))
        .route("/projects/{id}/cover", put(set_cover).post(set_cover).delete(delete_cover).layer(DefaultBodyLimit::max(MAX_COVER)))
        .route("/covers/{hash}", get(get_cover))
        .route("/release/{id}/{hash}", get(release_download))
        .route(
            "/projects/{id}/versions/{n}/stems",
            post(upload_version_stem).delete(delete_version_stems).layer(DefaultBodyLimit::max(MAX_AUDIO)),
        )
        .route("/public/{token}", get(public_project))
        .route("/public/{token}/play", post(public_play))
        .route("/public/{token}/unlock", post(public_unlock))
        .route("/public/{token}/download", post(public_download))
        .route("/projects/{id}/public/settings", put(set_share_settings))
        .route("/projects/{id}/insights", get(share_insights))
        .route("/uploads/{id}", axum::routing::put(upload_chunk).layer(DefaultBodyLimit::max(CHUNK_MAX)));
    Router::new()
        .route("/login", get(login))
        .route("/signin", get(signin))
        .route("/auth/discord/start", get(discord_start))
        .route("/auth/discord/callback", get(discord_callback))
        .nest("/api", api)
        .fallback_service(
            tower::ServiceBuilder::new()
                // The page changes with every server update: make Cloudflare and browsers check
                // with us each time instead of serving a copy that's hours old.
                .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("no-cache"),
                ))
                .service(
                    tower_http::services::ServeDir::new(web_dir.join("collab"))
                        .append_index_html_on_directories(true),
                ),
        )
        .with_state(c)
}

#[cfg(test)]
fn tests_cfg(dir: &std::path::Path) -> CollabConfig {
    tests::cfg(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests run in parallel and the settings are process-wide: one at a time here,
    /// or one test's CRATE_COLLAB_DIR ends up in another test's config.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn cfg(dir: &std::path::Path) -> CollabConfig {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CF_TEAM", "example-team");
        std::env::set_var("CF_AUD", "aud");
        std::env::set_var("CRATE_COLLAB_DIR", dir.to_string_lossy().to_string());
        CollabConfig::from_env(dir).unwrap()
    }

    #[test]
    fn contact_emails_are_checked() {
        assert_eq!(clean_email(" Amy@Example.com ").as_deref(), Some("amy@example.com"));
        assert!(clean_email("not an email").is_none());
        assert!(clean_email("a@b").is_none());
        assert!(clean_email("a@.com").is_none());
        assert!(clean_email("<script>@x.com").is_none());
        assert!(clean_email("a b@x.com").is_none());
    }

    #[test]
    fn avatars_only_accept_real_pictures() {
        assert_eq!(image_kind(b"\x89PNG\r\n\x1a\nrest").map(|k| k.0), Some("png"));
        assert_eq!(image_kind(&[0xff, 0xd8, 0xff, 0xe0]).map(|k| k.0), Some("jpg"));
        assert_eq!(image_kind(b"RIFF\0\0\0\0WEBPVP8 ").map(|k| k.0), Some("webp"));
        assert!(image_kind(b"<html><script>").is_none());
        assert!(image_kind(b"<svg onload=x>").is_none());
        let h = "a".repeat(64);
        assert!(clean_avatar_name(&format!("{h}.png")).is_some());
        assert!(clean_avatar_name(&format!("{h}.svg")).is_none());
        assert!(clean_avatar_name("../collab.json").is_none());
        assert!(clean_avatar_name(&format!("{}.png", "A".repeat(64))).is_none());
        assert!(clean_avatar_name("secret").is_none());
    }

    #[test]
    fn storage_counts_per_owner_and_quotas_hold() {
        let dir = std::env::temp_dir().join(format!("crate-quota-{}", rand_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cc = cfg(&dir);
        cc.owners = vec!["boss@x.com".into()];
        cc.default_quota = Some(1000);
        let c = Collab::new(cc, None);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut d = c.data.write().await;
            let v = |n, hash: &str, size| Version { n, by: "a@x.com".into(), at: 0, file: "a.flp".into(), size, hash: hash.into(), note: String::new(), flp: None, package: None, audio: None, stems: vec![] };
            let stem = Stem { name: "kick.wav".into(), by: "b@x.com".into(), at: 0, size: 300, hash: "s1".into() };
            let req = StemRequest { id: "r".into(), by: "a@x.com".into(), at: 0, version: 1, channels: vec![], note: String::new(), done: false, stems: vec![stem] };
            for (id, owner) in [("p1", "a@x.com"), ("p2", "a@x.com"), ("p3", "boss@x.com")] {
                d.projects.insert(id.into(), Project { id: id.into(), name: id.into(), owner: owner.into(), members: vec!["b@x.com".into()], created: 0, versions: vec![v(1, "h1", 400)], requests: vec![], share: None, release: None, share_opts: Default::default() });
            }
            d.projects.get_mut("p1").unwrap().requests.push(req);
            let u = usage(&d);
            // h1 is in two of a's projects but counted once; the stem a friend uploaded counts for a
            assert_eq!(u["a@x.com"], 700);
            assert_eq!(u["boss@x.com"], 400);
            assert_eq!(referenced(&d).values().sum::<u64>(), 700);
            // a has 1000 bytes: 300 more fits, 301 doesn't — also when b uploads into a's project
            assert!(c.check_room(&d, "a@x.com", "a@x.com", 300).is_ok());
            assert!(c.check_room(&d, "a@x.com", "b@x.com", 301).is_err());
            // owners have no limit; a custom 0 means no limit too
            assert!(c.check_room(&d, "boss@x.com", "boss@x.com", 1 << 20).is_ok());
            d.people.insert("a@x.com".into(), Person { quota_mb: Some(0), ..Default::default() });
            assert_eq!(c.quota(&d, "a@x.com"), None);
            d.people.get_mut("a@x.com").unwrap().quota_mb = Some(2);
            assert_eq!(c.quota(&d, "a@x.com"), Some(2 * 1024 * 1024));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn admin_decides_access_and_refusals_wait() {
        let dir = std::env::temp_dir().join(format!("crate-admin-{}", rand_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::remove_var("UPLINK_API_URL");
        let c = Collab::new(cfg(&dir), None);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // unknown person: refused and put on the waiting list
            assert!(c.allowed("new@x.com").await.is_err());
            assert_eq!(c.data.read().await.access["new@x.com"].status, "pending");
            // owner lets them in
            c.data.write().await.access.get_mut("new@x.com").unwrap().status = "allowed".into();
            assert!(c.allowed("new@x.com").await.is_ok());
            // blocked: refused
            c.data.write().await.access.get_mut("new@x.com").unwrap().status = "blocked".into();
            assert!(c.allowed("new@x.com").await.is_err());
        });
    }

    #[test]
    fn discord_webhooks_only() {
        assert!(clean_webhook(" https://discord.com/api/webhooks/123/abc ").is_some());
        assert!(clean_webhook("https://evil.example/api/webhooks/1/2").is_none());
        assert!(clean_webhook("http://discord.com/api/webhooks/1/2").is_none());
        assert!(clean_webhook("https://discord.com/api/webhooks/1/2 x").is_none());
    }

    #[test]
    fn discord_state_is_signed_and_expires() {
        let dir = std::env::temp_dir().join(format!("crate-dstate-{}", rand_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Collab::new(cfg(&dir), None);
        let st = c.discord_state("link", "a@x.com", "n123");
        let v = c.check_discord_state(&st).unwrap();
        assert_eq!(v["k"], "link");
        assert_eq!(v["e"], "a@x.com");
        let mut bad = st.clone();
        bad.insert(3, 'Z');
        assert!(c.check_discord_state(&bad).is_none());
    }

    #[test]
    fn blue_checks_for_owners_and_chosen_people() {
        let mut d = Data::default();
        let p = |v| Person { name: "x".into(), display: String::new(), username: String::new(), verified: v, gold: false, discord_id: String::new(), discord_name: String::new(), hide_check: false, quota_mb: None, avatar: String::new(), first_seen: 0, last_seen: 0, ..Default::default() };
        d.people.insert("owner@x.com".into(), p(false));
        d.people.insert("friend@x.com".into(), p(true));
        d.people.insert("other@x.com".into(), p(false));
        let v = checks(&d, &["owner@x.com".to_string()], ["other@x.com".into(), "friend@x.com".into(), "owner@x.com".into()]);
        assert_eq!(v, json!(["friend@x.com", "owner@x.com"]));
        // gold = close friend; hiding your check hides the gold one too
        d.people.insert("bestie@x.com".into(), Person { verified: true, gold: true, ..p(true) });
        d.people.insert("shy@x.com".into(), Person { verified: true, gold: true, hide_check: true, ..p(true) });
        // badges: one diamond + role squares, owner gets the wrench, hidden = none
        d.people.insert("vip@x.com".into(), Person { vip: true, gold: true, donator: true, ..p(true) });
        let owners = vec!["boss@x.com".to_string()];
        assert_eq!(badge_list(&owners, "vip@x.com", d.people.get("vip@x.com")), vec!["vip", "donator"]);
        assert_eq!(badge_list(&owners, "bestie@x.com", d.people.get("bestie@x.com")), vec!["friend"]);
        assert_eq!(badge_list(&owners, "boss@x.com", None), vec!["verified", "admin"]);
        assert!(badge_list(&owners, "shy@x.com", d.people.get("shy@x.com")).is_empty());
        // player: ranges and audio types
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-500", 100), Some((50, 99)));
        assert_eq!(audio_mime("Final MASTER.WAV"), Some("audio/wav"));
        assert_eq!(audio_mime("project.flp"), None);
        let g = golds(&d, ["bestie@x.com".into(), "shy@x.com".into(), "friend@x.com".into()]);
        assert_eq!(g, json!(["bestie@x.com"]));
    }

    #[test]
    fn usernames_are_clean_unique_and_resolve() {
        assert_eq!(clean_username(" @Some_Producer ").unwrap(), "some_producer");
        assert!(clean_username("ab").is_err());
        assert!(clean_username("bad name").is_err());
        assert!(clean_username("_x12").is_err());
        let mut d = Data::default();
        d.people.insert("a@x.com".into(), Person { name: "producer".into(), display: String::new(), username: String::new(), verified: false, gold: false, discord_id: String::new(), discord_name: String::new(), hide_check: false, quota_mb: None, avatar: String::new(), first_seen: 0, last_seen: 0, ..Default::default() });
        let u = make_username(&d, "a@x.com");
        assert_eq!(u, "producer");
        d.people.get_mut("a@x.com").unwrap().username = u;
        d.people.insert("b@x.com".into(), Person { name: "producer".into(), display: String::new(), username: String::new(), verified: false, gold: false, discord_id: String::new(), discord_name: String::new(), hide_check: false, quota_mb: None, avatar: String::new(), first_seen: 0, last_seen: 0, ..Default::default() });
        assert_eq!(make_username(&d, "b@x.com"), "producer2");
        assert_eq!(resolve_who(&d, "@PRODUCER").unwrap(), "a@x.com");
        assert_eq!(resolve_who(&d, "producer").unwrap(), "a@x.com");
        assert_eq!(resolve_who(&d, "Someone@Gmail.com").unwrap(), "someone@gmail.com");
        assert!(resolve_who(&d, "@nobody").is_err());
        assert!(username_taken(&d, "producer", "b@x.com"));
        assert!(!username_taken(&d, "producer", "a@x.com"));
    }

    #[test]
    fn tokens_roundtrip_and_reject_tampering() {
        let dir = std::env::temp_dir().join(format!("crate-collab-{}", std::process::id()));
        let c = Collab::new(cfg(&dir), None);
        let t = c.issue("a@b.com");
        assert_eq!(c.check_token(&t).as_deref(), Some("a@b.com"));
        let bad = t.replace("c1.", "c1.x");
        assert!(c.check_token(&bad).is_none());
        assert!(c.check_token("nonsense").is_none());
        // a token from another server (other secret) is rejected
        let other = format!("c1.{}.{}.{}", B64.encode("a@b.com"), now() + 100, "AAAA");
        assert!(c.check_token(&other).is_none());
        // the generated secret was persisted
        assert!(dir.join("secret").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;
    #[test]
    fn today_is_a_date() {
        let t = today();
        assert_eq!(t.len(), 10);
        assert!(t.as_str() >= "2025-01-01");
        let mut r = Release { date: "2000-01-01".into(), ..Default::default() };
        assert_eq!(release_status(Some(&r)), "released");
        r.date = "2999-01-01".into();
        r.status = "mixing".into();
        assert_eq!(release_status(Some(&r)), "mixing");
        assert_eq!(release_status(None), "in progress");
        assert!(Release { video: "javascript:x".into(), ..Default::default() }.clean().is_err());
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;
    #[test]
    fn release_tags_go_into_a_wav() {
        use lofty::file::TaggedFileExt;
        use lofty::tag::{Accessor, ItemKey, TagType};
        let p = std::env::temp_dir().join(format!("crate-tag-{}.wav", rand_hex(4)));
        // 0.1 s of silence, 16-bit mono 8 kHz
        let n = 800u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&8000u32.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n * 2).to_le_bytes());
        b.extend(std::iter::repeat(0u8).take((n * 2) as usize));
        std::fs::write(&p, b).unwrap();
        let r = Release { title: "Drop That".into(), artists: "DJ A & DJ B".into(), isrc: "BEXXX2600001".into(), date: "2026-12-24".into(), genre: "Hardstyle".into(), bpm: "150".into(), ..Default::default() };
        // a 1×1 PNG as cover
        let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 10, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1, 0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82];
        write_release_tags(&p, &r, "project", Some(png)).unwrap();
        let f = lofty::read_from_path(&p).unwrap();
        let t = f.tag(TagType::Id3v2).expect("ID3v2 tag in the WAV");
        assert_eq!(t.title().as_deref(), Some("Drop That"));
        assert_eq!(t.artist().as_deref(), Some("DJ A & DJ B"));
        assert_eq!(t.get_string(&ItemKey::Isrc), Some("BEXXX2600001"));
        assert_eq!(t.pictures().len(), 1);
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn plays_come_from_a_local_copy_and_the_oldest_copies_go_first() {
        let root = std::env::temp_dir().join(format!("crate-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut cfg = super::tests_cfg(&root.join("data"));
        cfg.cache_dir = Some(root.join("cache"));
        cfg.cache_bytes = 1_000_000_000;
        let c = Collab::new(cfg, None);
        std::fs::create_dir_all(root.join("data/blobs")).unwrap();
        let hash = "a".repeat(64);
        std::fs::write(c.blob(&hash), vec![7u8; 300_000]).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            assert!(c.cached(&hash).is_none());
            c.warm(&hash);
            for _ in 0..100 {
                if c.cached(&hash).is_some() && c.warming.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let p = c.cached(&hash).expect("a local copy");
            assert_eq!(std::fs::read(p).unwrap().len(), 300_000);
        });
        // LRU: three files of 100 bytes, room for two → the least recently used one goes
        let d = root.join("lru");
        std::fs::create_dir_all(&d).unwrap();
        for (i, n) in ["old", "mid", "new"].iter().enumerate() {
            std::fs::write(d.join(n), [0u8; 100]).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(100 - i as u64 * 10);
            std::fs::File::options().write(true).open(d.join(n)).unwrap().set_modified(t).unwrap();
        }
        trim_cache(&d, 200);
        assert!(!d.join("old").exists() && d.join("mid").exists() && d.join("new").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn playback_starts_at_full_speed() {
        use futures_util::StreamExt;
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // 2 MB at 1 MB/s would take 2 s paced; with 2 MB free it's instant
            let chunks: Vec<std::io::Result<axum::body::Bytes>> = (0..2).map(|_| Ok(axum::body::Bytes::from(vec![0u8; 1024 * 1024]))).collect();
            let lane = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
            let t0 = std::time::Instant::now();
            let n = paced_after(futures_util::stream::iter(chunks), 1_000_000, lane, 2 * 1024 * 1024).count().await;
            assert_eq!(n, 2);
            assert!(t0.elapsed() < Duration::from_millis(300), "{:?}", t0.elapsed());
        });
    }
}

#[cfg(test)]
mod share_tests {
    use super::*;
    use tower::ServiceExt;

    async fn call(
        r: &Router,
        method: &str,
        path: &str,
        hdrs: &[(&str, &str)],
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(format!("/api{path}"))
            .header("content-type", "application/json");
        for (k, v) in hdrs {
            req = req.header(*k, *v);
        }
        let res = r
            .clone()
            .oneshot(req.body(axum::body::Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let st = res.status();
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (st, serde_json::from_slice(&b).unwrap_or(json!(null)))
    }

    #[test]
    fn password_expiry_downloads_and_listens() {
        let dir = std::env::temp_dir().join(format!("crate-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = Collab::new(super::tests_cfg(&dir), None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let audio = Audio {
                name: "m.wav".into(),
                by: "a@x.com".into(),
                at: 1,
                size: 1,
                hash: "c".repeat(64),
                duration: 1.0,
                peaks: vec![],
                lufs: Some(-9.0),
            };
            {
                let mut d = c.data.write().await;
                let v = Version {
                    n: 1,
                    by: "a@x.com".into(),
                    at: 1,
                    file: "a.flp".into(),
                    size: 1,
                    hash: "h".into(),
                    note: String::new(),
                    flp: None,
                    package: None,
                    audio: Some(audio),
                    stems: vec![],
                };
                d.projects.insert(
                    "p1".into(),
                    Project {
                        id: "p1".into(),
                        name: "Doom".into(),
                        owner: "a@x.com".into(),
                        members: vec!["b@x.com".into()],
                        created: 0,
                        versions: vec![v],
                        requests: vec![],
                        share: None,
                        release: None,
                        share_opts: Default::default(),
                    },
                );
            }
            let r = router(c.clone(), dir.clone());
            let a = format!("Bearer {}", c.issue("a@x.com"));
            let b = format!("Bearer {}", c.issue("b@x.com"));
            let (_, j) = call(
                &r,
                "POST",
                "/projects/p1/public",
                &[("authorization", &a)],
                json!({"on": true}),
            )
            .await;
            let tok = j["share"].as_str().unwrap().to_string();
            let hash = "c".repeat(64);
            // open link: plays, no downloads
            let (st, j) = call(&r, "GET", &format!("/public/{tok}"), &[], json!(null)).await;
            assert_eq!(st, StatusCode::OK);
            assert_eq!(j["downloads"], false);
            assert_eq!(j["versions"][0]["audio"]["lufs"], -9.0);
            let (st, _) = call(
                &r,
                "POST",
                &format!("/public/{tok}/download"),
                &[],
                json!({"hash": hash}),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            // only the owner changes settings
            let (st, _) = call(
                &r,
                "PUT",
                "/projects/p1/public/settings",
                &[("authorization", &b)],
                json!({"downloads": true}),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            let (st, j) = call(
                &r,
                "PUT",
                "/projects/p1/public/settings",
                &[("authorization", &a)],
                json!({"password": "beat123", "downloads": true}),
            )
            .await;
            assert_eq!(st, StatusCode::OK, "{j}");
            assert!(!serde_json::to_string(&c.data.read().await.projects)
                .unwrap()
                .contains("beat123"));
            // locked now: needs the key
            let (st, j) = call(&r, "GET", &format!("/public/{tok}"), &[], json!(null)).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED);
            assert_eq!(j["locked"], true);
            let (st, _) = call(
                &r,
                "POST",
                &format!("/public/{tok}/unlock"),
                &[],
                json!({"password": "nope"}),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            let (st, j) = call(
                &r,
                "POST",
                &format!("/public/{tok}/unlock"),
                &[],
                json!({"password": "beat123"}),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            let key = j["key"].as_str().unwrap().to_string();
            let h = [
                ("x-share-key", key.as_str()),
                ("cf-ipcountry", "BE"),
                ("user-agent", "t"),
            ];
            let (st, _) = call(&r, "GET", &format!("/public/{tok}"), &h, json!(null)).await;
            assert_eq!(st, StatusCode::OK);
            // play twice (counted once), download once
            for _ in 0..2 {
                let (st, _) = call(
                    &r,
                    "POST",
                    &format!("/public/{tok}/play"),
                    &h,
                    json!({"hash": hash}),
                )
                .await;
                assert_eq!(st, StatusCode::OK);
            }
            let (st, j) = call(
                &r,
                "POST",
                &format!("/public/{tok}/download"),
                &h,
                json!({"hash": hash}),
            )
            .await;
            assert_eq!(st, StatusCode::OK, "{j}");
            assert!(j["url"].as_str().unwrap().contains("/play/"));
            let (_, j) = call(
                &r,
                "GET",
                "/projects/p1/insights",
                &[("authorization", &b)],
                json!(null),
            )
            .await;
            assert_eq!(
                (
                    j["plays"].as_u64(),
                    j["downloads"].as_u64(),
                    j["listeners"].as_u64()
                ),
                (Some(1), Some(1), Some(1))
            );
            assert_eq!(j["countries"]["BE"], 2);
            // a new password makes the old key stop working
            call(
                &r,
                "PUT",
                "/projects/p1/public/settings",
                &[("authorization", &a)],
                json!({"password": "other1", "downloads": true}),
            )
            .await;
            let (st, _) = call(&r, "GET", &format!("/public/{tok}"), &h, json!(null)).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED);
            // expired link
            call(
                &r,
                "PUT",
                "/projects/p1/public/settings",
                &[("authorization", &a)],
                json!({"password": "", "expires": now() + 100}),
            )
            .await;
            c.data
                .write()
                .await
                .projects
                .get_mut("p1")
                .unwrap()
                .share_opts
                .expires = Some(now() - 1);
            let (st, _) = call(&r, "GET", &format!("/public/{tok}"), &[], json!(null)).await;
            assert_eq!(st, StatusCode::GONE);
            // too many wrong passwords: slowed down
            call(
                &r,
                "PUT",
                "/projects/p1/public/settings",
                &[("authorization", &a)],
                json!({"password": "x2345", "expires": now() + 100}),
            )
            .await;
            let mut last = StatusCode::OK;
            for _ in 0..12 {
                last = call(
                    &r,
                    "POST",
                    &format!("/public/{tok}/unlock"),
                    &[],
                    json!({"password": "bad"}),
                )
                .await
                .0;
            }
            assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
        });
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    fn clean_up_keeps_version_stems_and_covers() {
        let mut d = Data::default();
        let stem = Audio { name: "kick.wav".into(), by: "a".into(), at: 1, size: 5, hash: "s1".into(), duration: 0.0, peaks: vec![], lufs: None };
        let v = Version { n: 1, by: "a".into(), at: 1, file: "a.flp".into(), size: 1, hash: "v1".into(), note: String::new(), flp: None, package: None, audio: None, stems: vec![stem] };
        let mut rel = Release::default();
        rel.cover = Some("cv".into());
        d.projects.insert("p".into(), Project { id: "p".into(), name: "x".into(), owner: "a".into(), members: vec![], created: 0, versions: vec![v], requests: vec![], share: None, release: Some(rel), share_opts: Default::default() });
        let r = referenced(&d);
        assert!(r.contains_key("s1") && r.contains_key("cv") && r.contains_key("v1"));
    }
}
