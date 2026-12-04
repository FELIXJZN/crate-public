//! Project versions ("Splice Studio" style): every time a DAW project file is
//! saved, Crate keeps a copy. Versions can be starred, noted, opened as a copy
//! or made current again.
//!
//! On disk (in the app data folder):
//!   projects/index.json        folders, projects, versions, settings
//!   projects/blobs/<sha256>    file contents, deduplicated

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

/// Project file types Crate tracks, with the DAW they belong to.
pub const PROJECT_EXTS: &[(&str, &str)] = &[
    ("flp", "FL Studio"),
    ("als", "Ableton Live"),
    ("rpp", "REAPER"),
    ("cpr", "Cubase"),
    ("song", "Studio One"),
    ("bwproject", "Bitwig"),
    ("ptx", "Pro Tools"),
];

/// zstd level: 9 packs FL projects to a fraction of their size and is still quick.
const ZSTD_LEVEL: i32 = 9;

/// Files bigger than this are not versioned (a project file this big is unusual).
const MAX_FILE: u64 = 512 * 1024 * 1024;

pub fn daw_for(ext: &str) -> Option<&'static str> {
    PROJECT_EXTS.iter().find(|(e, _)| *e == ext).map(|(_, d)| *d)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// True for real project files; false for DAW backups/autosaves and temp files.
pub fn is_project_file(path: &Path) -> bool {
    let ext = match path.extension().and_then(|e| e.to_str()) {
        Some(e) => e.to_lowercase(),
        None => return false,
    };
    if daw_for(&ext).is_none() {
        return false;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if name.starts_with('~') || name.starts_with("._") || name.starts_with(".~") {
        return false;
    }
    // FL Studio: "Song (autosave).flp", "Song (overwritten at 3h12).flp"
    if name.contains("(autosave)") || name.contains("(overwritten at") {
        return false;
    }
    // FL Studio and Ableton keep their own backups directly in a "Backup" folder.
    // (Only the direct parent is checked, so a library under e.g. Z:\backups still works.)
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    parent != "backup"
}

/// All project files under the given folders (offline folders are skipped).
pub fn find_project_files(folders: &[String]) -> Vec<PathBuf> {
    let mut out = vec![];
    for folder in folders {
        if !Path::new(folder).is_dir() {
            continue;
        }
        for e in WalkDir::new(folder).follow_links(false).into_iter().filter_map(|e| e.ok()) {
            if e.file_type().is_file() && is_project_file(e.path()) {
                out.push(e.into_path());
            }
        }
    }
    out
}

// ------------------------------------------------------------------ FL Studio .flp

/// What we can read from an .flp file without FL Studio.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct FlpInfo {
    pub fl_version: Option<String>,
    pub tempo: Option<f32>,
    pub title: Option<String>,
    pub samples: Vec<String>,
    /// Plugins used (generators and effects): VST names, or FL's native plugin names.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Channels and mixer slots with the plugin they use (for stem requests).
    #[serde(default)]
    pub channels: Vec<FlpChannel>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct FlpChannel {
    /// The name shown in FL (falls back to the plugin name).
    pub name: String,
    pub plugin: String,
    /// True for third-party plugins (VST/VST3/CLAP), false for FL's own.
    #[serde(default)]
    pub external: bool,
}

/// FL's own helper "plugins" that aren't worth listing.
const SKIP_PLUGINS: &[&str] = &["fruity wrapper", "sampler", "audio clip", "automation clip", "layer", "fruity send"];

/// The VST name inside a "Fruity Wrapper" plugin-data event (id 213).
fn vst_name(data: &[u8]) -> Option<String> {
    let kind = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?);
    if kind != 8 && kind != 10 {
        return None;
    }
    let (mut i, mut name, mut path) = (4usize, None, None);
    while i + 12 <= data.len() {
        let id = u32::from_le_bytes(data[i..i + 4].try_into().ok()?);
        let size = u64::from_le_bytes(data[i + 4..i + 12].try_into().ok()?) as usize;
        let body = data.get(i + 12..i + 12 + size)?;
        i += 12 + size;
        let text = || String::from_utf8_lossy(body).trim_end_matches('\0').trim().to_string();
        match id {
            54 => name = Some(text()),
            55 => path = Some(text()),
            _ => {}
        }
    }
    name.filter(|n| !n.is_empty()).or_else(|| {
        let p = path?;
        let file = p.rsplit(['\\', '/']).next()?.to_string();
        Some(file.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(file))
    })
}

fn decode_text(data: &[u8], utf16: bool) -> String {
    let s = if utf16 && data.len() >= 2 {
        let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(data).into_owned()
    };
    s.trim_end_matches('\0').trim().to_string()
}

/// Where the event at `i` ends (id, data start, data end), or None if it runs past the file.
fn next_event(bytes: &[u8], mut i: usize) -> Option<(u8, usize, usize)> {
    let id = *bytes.get(i)?;
    i += 1;
    let size = match id {
        0..=63 => 1,
        64..=127 => 2,
        128..=191 => 4,
        _ => {
            let mut len = 0usize;
            let mut shift = 0;
            loop {
                let b = *bytes.get(i)?;
                i += 1;
                len |= ((b & 0x7f) as usize) << shift;
                if b & 0x80 == 0 {
                    break;
                }
                shift += 7;
                if shift > 28 {
                    return None;
                }
            }
            len
        }
    };
    let end = i.checked_add(size)?;
    (end <= bytes.len()).then_some((id, i, end))
}

/// Does reading events from `i` add up to the end of the data? The server only keeps
/// the first 64 MB of a project, so a last event cut off by that still counts.
fn walks_to_end(bytes: &[u8], mut i: usize) -> bool {
    while i < bytes.len() {
        match next_event(bytes, i) {
            Some((_, _, end)) => i = end,
            None => return bytes.len() >= 64 * 1024 * 1024 && bytes.len() - i < 8 * 1024 * 1024,
        }
    }
    i == bytes.len()
}

/// FL Studio 2026 (26.x) writes a few header events whose size doesn't follow the usual
/// rules, which throws the reader off and loses every channel after them. If the stream
/// from `start` doesn't add up, find the first later offset from which it does.
fn resync_point(bytes: &[u8], start: usize) -> Option<usize> {
    if walks_to_end(bytes, start) {
        return None;
    }
    let limit = bytes.len().min(start + 4096);
    (start + 1..limit).find(|&j| walks_to_end(bytes, j))
}

/// Parse the event stream of an FL Studio project.
pub fn parse_flp(bytes: &[u8]) -> Option<FlpInfo> {
    if bytes.len() < 22 || &bytes[0..4] != b"FLhd" {
        return None;
    }
    let hlen = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    let mut i = 8 + hlen;
    if bytes.get(i..i + 4)? != b"FLdt" {
        return None;
    }
    i += 8;
    // Only trust the header part (before a resync) for the version and the tempo.
    let resync = resync_point(bytes, i);
    let mut info = FlpInfo::default();
    if let Some(j) = resync {
        if let Some((199, a, b)) = next_event(bytes, i) {
            let v = decode_text(&bytes[a..b], false);
            if !v.is_empty() && v.len() <= 24 && v.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
                info.fl_version = Some(v);
            }
        }
        // tempo: event 156 = BPM × 1000, wherever it sits in the header
        for k in i..j.saturating_sub(4) {
            if bytes[k] == 156 {
                let t = u32::from_le_bytes(bytes[k + 1..k + 5].try_into().ok()?) as f32 / 1000.0;
                if t > 10.0 && t < 1000.0 && (t * 1000.0).fract() == 0.0 {
                    info.tempo = Some(t);
                    break;
                }
            }
        }
        i = j;
    }
    let mut seen = HashSet::new();
    let mut seen_plugins = HashSet::new();
    let mut cur: Option<FlpChannel> = None;
    let mut add_plugin = |info: &mut FlpInfo, name: String| {
        let low = name.to_lowercase();
        if !name.is_empty() && !SKIP_PLUGINS.contains(&low.as_str()) && seen_plugins.insert(low) {
            info.plugins.push(name);
        }
    };
    // FL 11.5+ stores text as UTF-16LE; older files are ANSI.
    let mut utf16 = info.fl_version.as_deref().map_or(true, |v| {
        let major: u32 = v.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(20);
        let minor: u32 = v.split('.').nth(1).and_then(|m| m.parse().ok()).unwrap_or(0);
        major > 11 || (major == 11 && minor >= 5)
    });
    while i < bytes.len() {
        let id = bytes[i];
        i += 1;
        let size = match id {
            0..=63 => 1,
            64..=127 => 2,
            128..=191 => 4,
            _ => {
                let mut len = 0usize;
                let mut shift = 0;
                loop {
                    let b = *bytes.get(i)?;
                    i += 1;
                    len |= ((b & 0x7f) as usize) << shift;
                    if b & 0x80 == 0 {
                        break;
                    }
                    shift += 7;
                    if shift > 28 {
                        return Some(info);
                    }
                }
                len
            }
        };
        let Some(data) = bytes.get(i..i + size) else { break };
        i += size;
        match id {
            // WORD tempo (very old projects)
            66 if info.tempo.is_none() => {
                info.tempo = Some(u16::from_le_bytes([data[0], data[1]]) as f32);
            }
            // DWORD fine tempo (BPM × 1000)
            156 => {
                let t = u32::from_le_bytes(data.try_into().ok()?) as f32 / 1000.0;
                if t > 10.0 && t < 1000.0 {
                    info.tempo = Some(t);
                }
            }
            // Version string, always ASCII; decides how the other text events are encoded.
            199 => {
                let v = decode_text(data, false);
                // Newer FL versions reuse id 199 later in the file for other data:
                // only the first value that looks like "21.2.3.4567" is the version.
                let looks_like_version = !v.is_empty()
                    && v.len() <= 24
                    && v.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
                    && v.chars().next().map_or(false, |ch| ch.is_ascii_digit());
                if info.fl_version.is_some() || !looks_like_version {
                    continue;
                }
                let major: u32 = v.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(20);
                let minor: u32 = v.split('.').nth(1).and_then(|m| m.parse().ok()).unwrap_or(0);
                utf16 = major > 11 || (major == 11 && minor >= 5);
                info.fl_version = Some(v);
            }
            194 => {
                let t = decode_text(data, utf16);
                if !t.is_empty() {
                    info.title = Some(t);
                }
            }
            196 => {
                let p = decode_text(data, utf16);
                if !p.is_empty() && seen.insert(p.to_lowercase()) {
                    info.samples.push(p);
                }
            }
            // Native plugin name (e.g. "Fruity Limiter", "Sytrus"); VSTs show up as "Fruity Wrapper".
            201 => {
                let n = decode_text(data, utf16);
                if let Some(c) = cur.take() {
                    info.channels.push(c);
                }
                if !n.is_empty() && !SKIP_PLUGINS.contains(&n.to_lowercase().as_str()) || n.eq_ignore_ascii_case("fruity wrapper") {
                    cur = Some(FlpChannel { name: String::new(), plugin: n.clone(), external: false });
                }
                add_plugin(&mut info, n);
            }
            213 => {
                if let Some(n) = vst_name(data) {
                    if let Some(c) = cur.as_mut() {
                        c.plugin = n.clone();
                        c.external = true;
                    }
                    add_plugin(&mut info, n);
                }
            }
            203 => {
                let n = decode_text(data, utf16);
                if let Some(c) = cur.as_mut() {
                    if c.name.is_empty() {
                        c.name = n;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(c) = cur.take() {
        info.channels.push(c);
    }
    for c in info.channels.iter_mut() {
        if c.name.is_empty() {
            c.name = c.plugin.clone();
        }
    }
    info.channels.retain(|c| !c.plugin.eq_ignore_ascii_case("fruity wrapper"));
    Some(info)
}

// ------------------------------------------------------------------ store

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Version {
    /// Version number within the project (v1, v2, …); never reused.
    pub n: u32,
    pub hash: String,
    pub size: u64,
    /// When the DAW saved the file (file modified time).
    pub saved: u64,
    /// When Crate captured it.
    pub captured: u64,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub flp: Option<FlpInfo>,
    /// A render (bounce/demo) you assigned to this version. Crate keeps its own copy,
    /// because FL overwrites "project.wav" on every render.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<VersionAudio>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VersionAudio {
    /// Original file name, e.g. "doom.wav"
    pub name: String,
    /// Stored as audio/<file> in the history folder
    pub file: String,
    pub size: u64,
    /// When it was assigned
    pub at: u64,
}

/// Audio found next to a project: renders of the whole track and exported stems.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Media {
    pub bounces: Vec<MediaFile>,
    pub stems: Vec<MediaFile>,
    /// Folder the newest stem set is in
    pub stems_dir: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct MediaFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: u64,
}

/// Keep at least 500 MB (or 2 % of what's being written, if more) free after writing.
pub fn ensure_space_at(dir: &Path, need: u64) -> Result<(), String> {
    let Ok(free) = fs4::available_space(dir) else { return Ok(()) }; // unknown: don't block
    let reserve = (500u64 * 1024 * 1024).max(need / 50);
    if free < need.saturating_add(reserve) {
        let gb = |b: u64| b as f64 / 1_073_741_824.0;
        return Err(format!(
            "Not enough disk space in {} ({:.1} GB free, {:.2} GB needed + a little room). Free some space or move the history (Settings).",
            dir.display(),
            gb(free),
            gb(need)
        ));
    }
    Ok(())
}

pub const AUDIO_EXTS: [&str; 7] = ["wav", "mp3", "flac", "ogg", "m4a", "aif", "aiff"];

pub fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

/// Look next to a project for renders and stems.
/// - bounce: "<project>.wav" (FL's default render name), also "<project> (2).wav", "<project> master.wav"…
/// - stems: "<project>_<track>.wav" (FL: Export with "Split mixer tracks"), or any audio in a
///   subfolder whose name has "stem" in it or equals the project name. Only the newest set is
///   returned: files written within 15 minutes of the newest stem.
pub fn find_media(project: &Path) -> Media {
    let mut m = Media::default();
    let Some(dir) = project.parent() else { return m };
    let stem = project.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if stem.is_empty() {
        return m;
    }
    let info = |p: &Path| -> Option<MediaFile> {
        let md = std::fs::metadata(p).ok()?;
        if !md.is_file() || md.len() < 1024 {
            return None;
        }
        Some(MediaFile {
            path: p.to_string_lossy().to_string(),
            name: p.file_name()?.to_string_lossy().to_string(),
            size: md.len(),
            modified: md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0),
        })
    };
    let mut stems: Vec<MediaFile> = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else { return m };
    for e in rd.filter_map(|e| e.ok()).take(5000) {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_lowercase();
        if p.is_dir() {
            let base = name.as_str();
            if base.contains("stem") || base == stem {
                if let Ok(sub) = std::fs::read_dir(&p) {
                    for f in sub.filter_map(|e| e.ok()).take(500) {
                        let fp = f.path();
                        if is_audio(&fp) {
                            if let Some(i) = info(&fp) {
                                stems.push(i);
                            }
                        }
                    }
                }
            }
            continue;
        }
        if !is_audio(&p) {
            continue;
        }
        let fstem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if let Some(rest) = fstem.strip_prefix(&stem) {
            if rest.starts_with('_') && rest.len() > 1 {
                if let Some(i) = info(&p) {
                    stems.push(i);
                }
            } else if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('-') || rest.starts_with('(') || rest.starts_with('[') {
                if let Some(i) = info(&p) {
                    m.bounces.push(i);
                }
            }
        }
    }
    m.bounces.sort_by(|a, b| b.modified.cmp(&a.modified));
    m.bounces.truncate(20);
    if let Some(newest) = stems.iter().map(|s| s.modified).max() {
        stems.retain(|s| newest.saturating_sub(s.modified) <= 15 * 60);
        // keep the newest set in one folder
        let dir_of = |s: &MediaFile| Path::new(&s.path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let newest_dir = stems.iter().max_by_key(|s| s.modified).map(dir_of).unwrap_or_default();
        stems.retain(|s| dir_of(s) == newest_dir);
        stems.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        stems.truncate(64);
        m.stems_dir = newest_dir;
    }
    m.stems = stems;
    m
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Project {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub daw: String,
    #[serde(default)]
    pub next_n: u32,
    #[serde(default)]
    pub pinned: bool,
    pub versions: Vec<Version>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectSettings {
    /// Keep at most this many unstarred versions per project (0 = keep all).
    #[serde(default)]
    pub keep_unstarred: usize,
    /// Keep running in the tray when the window is closed, so saves keep being logged.
    #[serde(default = "yes")]
    pub background: bool,
}
fn yes() -> bool {
    true
}
impl Default for ProjectSettings {
    fn default() -> Self {
        ProjectSettings { keep_unstarred: 0, background: true }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct ProjectIndex {
    pub folders: Vec<String>,
    pub projects: BTreeMap<String, Project>,
    #[serde(default)]
    pub settings: ProjectSettings,
    /// Set once the default DAW folders have been offered, so removing them sticks.
    #[serde(default)]
    pub initialized: bool,
}

/// What the UI gets: projects with a little extra state.
#[derive(Serialize, Clone)]
pub struct ProjectsView {
    pub folders: Vec<FolderInfo>,
    pub projects: Vec<ProjectView>,
    pub settings: ProjectSettings,
    pub storage_bytes: u64,
    /// Folder where the history (index + copies) is kept.
    pub storage_dir: String,
}
#[derive(Serialize, Clone)]
pub struct FolderInfo {
    pub path: String,
    pub online: bool,
}
#[derive(Serialize, Clone)]
pub struct ProjectView {
    #[serde(flatten)]
    pub project: Project,
    pub exists: bool,
    pub folder: String,
}

pub struct ProjectStore {
    pub dir: PathBuf,
    pub index: ProjectIndex,
}

/// A project read by an older Crate that tripped over FL Studio 2026's header: it shows
/// a version but no plugins, samples or channels. Worth reading again.
pub fn needs_reparse(f: &FlpInfo) -> bool {
    let major: u32 = f.fl_version.as_deref().and_then(|v| v.split('.').next()).and_then(|m| m.parse().ok()).unwrap_or(0);
    major >= 25 && f.plugins.is_empty() && f.samples.is_empty() && f.channels.is_empty()
}

impl ProjectStore {
    /// Read again the versions an older Crate couldn't look inside (FL 2026 files).
    /// Returns how many were fixed; the caller saves.
    pub fn reparse_broken(&mut self) -> usize {
        let todo: Vec<(String, usize, String)> = self
            .index
            .projects
            .iter()
            .flat_map(|(k, p)| {
                p.versions
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.flp.as_ref().map_or(false, needs_reparse))
                    .map(move |(i, v)| (k.clone(), i, v.hash.clone()))
            })
            .collect();
        let mut fixed = 0;
        for (k, i, hash) in todo {
            let Ok(bytes) = self.read_blob(&hash) else { continue };
            let Some(f) = parse_flp(&bytes) else { continue };
            if needs_reparse(&f) {
                continue;
            }
            if let Some(v) = self.index.projects.get_mut(&k).and_then(|p| p.versions.get_mut(i)) {
                v.flp = Some(f);
                fixed += 1;
            }
        }
        fixed
    }

    pub fn open(dir: PathBuf) -> ProjectStore {
        let read = |name: &str| std::fs::read(dir.join(name)).ok().and_then(|b| serde_json::from_slice::<ProjectIndex>(&b).ok());
        let index = match read("index.json") {
            Some(i) => i,
            None => {
                // damaged or half-written (power cut, full disk): fall back to the last good copy
                let had = dir.join("index.json").exists();
                match read("index.json.bak") {
                    Some(i) => {
                        if had {
                            let _ = std::fs::copy(dir.join("index.json"), dir.join("index.json.damaged"));
                            eprintln!("index.json was damaged; restored the history list from index.json.bak");
                        }
                        i
                    }
                    None => ProjectIndex::default(),
                }
            }
        };
        ProjectStore { dir, index }
    }

    /// Free space where the history is kept (None when it can't be told, e.g. some network drives).
    pub fn free_space(&self) -> Option<u64> {
        fs4::available_space(&self.dir).ok()
    }

    /// Refuse to write `need` bytes when that would leave the disk (almost) full.
    pub fn ensure_space(&self, need: u64) -> Result<(), String> {
        ensure_space_at(&self.dir, need)
    }

    /// Old, uncompressed copies (Crate 0.2–0.4).
    fn blob_path(&self, hash: &str) -> PathBuf {
        self.dir.join("blobs").join(hash)
    }

    /// Compressed copies (zstd): what Crate writes now.
    fn zst_path(&self, hash: &str) -> PathBuf {
        self.dir.join("blobs").join(format!("{hash}.zst"))
    }

    fn has_blob(&self, hash: &str) -> bool {
        self.zst_path(hash).exists() || self.blob_path(hash).exists()
    }

    fn write_blob(&self, hash: &str, bytes: &[u8]) -> Result<(), String> {
        let dest = self.zst_path(hash);
        std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        // big files get a lighter level: much less CPU, nearly the same size
        let level = if bytes.len() > 16 * 1024 * 1024 { 3 } else { ZSTD_LEVEL };
        let packed = zstd::bulk::compress(bytes, level).map_err(|e| e.to_string())?;
        let tmp = dest.with_extension("tmp");
        std::fs::write(&tmp, packed).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())
    }

    fn read_blob(&self, hash: &str) -> Result<Vec<u8>, String> {
        match std::fs::read(self.zst_path(hash)) {
            Ok(packed) => zstd::stream::decode_all(packed.as_slice()).map_err(|e| format!("Stored copy is damaged: {e}")),
            Err(_) => std::fs::read(self.blob_path(hash)).map_err(|e| format!("Stored copy is missing: {e}")),
        }
    }

    /// Compress copies stored by older Crate versions. Returns (files, bytes saved).
    /// Safe to stop at any point: each file is replaced only after its .zst is written.
    pub fn compact(&self, mut progress: impl FnMut(usize, usize)) -> (usize, u64) {
        let raw: Vec<PathBuf> = std::fs::read_dir(self.dir.join("blobs"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_none())
                    .collect()
            })
            .unwrap_or_default();
        let (mut n, mut saved) = (0, 0u64);
        for (i, p) in raw.iter().enumerate() {
            let Some(hash) = p.file_name().and_then(|n| n.to_str()) else { continue };
            if self.ensure_space(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).is_err() {
                break; // try again another time, with more room
            }
            let Ok(bytes) = std::fs::read(p) else { continue };
            if self.write_blob(hash, &bytes).is_ok() {
                let packed = std::fs::metadata(self.zst_path(hash)).map(|m| m.len()).unwrap_or(0);
                saved += (bytes.len() as u64).saturating_sub(packed);
                let _ = std::fs::remove_file(p);
                n += 1;
            }
            progress(i + 1, raw.len());
        }
        (n, saved)
    }

    pub fn save(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let file = self.dir.join("index.json");
        let tmp = self.dir.join("index.json.tmp");
        let data = serde_json::to_vec(&self.index).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, &data).map_err(|e| format!("Couldn't save the history list ({e}). Is the disk full?"))?;
        // the previous good list stays as index.json.bak, for when this one ever gets damaged
        if file.exists() {
            let _ = std::fs::copy(&file, self.dir.join("index.json.bak"));
        }
        std::fs::rename(&tmp, &file).map_err(|e| e.to_string())
    }

    pub fn view(&self) -> ProjectsView {
        let folders = &self.index.folders;
        let projects = self
            .index
            .projects
            .values()
            .map(|p| ProjectView {
                exists: Path::new(&p.path).is_file(),
                folder: folders
                    .iter()
                    .filter(|f| Path::new(&p.path).starts_with(f))
                    .max_by_key(|f| f.len())
                    .cloned()
                    .unwrap_or_default(),
                project: p.clone(),
            })
            .collect();
        let storage_bytes = std::fs::read_dir(self.dir.join("blobs"))
            .map(|rd| rd.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        ProjectsView {
            folders: folders
                .iter()
                .map(|f| FolderInfo { path: f.clone(), online: Path::new(f).is_dir() })
                .collect(),
            projects,
            settings: self.index.settings.clone(),
            storage_bytes,
            storage_dir: self.dir.to_string_lossy().to_string(),
        }
    }

    /// Is this path inside one of the watched folders?
    pub fn watches(&self, path: &Path) -> bool {
        self.index.folders.iter().any(|f| path.starts_with(f))
    }

    /// Snapshot `path` if its content differs from the newest stored version.
    /// Returns the new version number, or None when nothing changed.
    pub fn capture(&mut self, path: &Path, note: &str) -> Result<Option<u32>, String> {
        if !is_project_file(path) {
            return Ok(None);
        }
        let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if !md.is_file() || md.len() > MAX_FILE || md.len() == 0 {
            return Ok(None);
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let key = path.to_string_lossy().to_string();
        self.ensure_space(bytes.len() as u64)?;
        if let Some(p) = self.index.projects.get(&key) {
            if p.versions.last().map(|v| v.hash == hash).unwrap_or(false) {
                return Ok(None);
            }
        }
        if !self.has_blob(&hash) {
            self.write_blob(&hash, &bytes)?;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let saved = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or_else(now);
        let flp = if ext == "flp" { parse_flp(&bytes) } else { None };
        let p = self.index.projects.entry(key.clone()).or_insert_with(|| Project {
            path: key,
            name: path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string(),
            daw: daw_for(&ext).unwrap_or("").to_string(),
            ext,
            next_n: 1,
            pinned: false,
            versions: vec![],
        });
        let n = p.next_n.max(1);
        p.next_n = n + 1;
        p.versions.push(Version {
            n,
            hash,
            size: bytes.len() as u64,
            saved,
            captured: now(),
            starred: false,
            note: note.to_string(),
            flp,
            audio: None,
        });
        let keep = self.index.settings.keep_unstarred;
        if keep > 0 {
            self.prune(keep);
        }
        Ok(Some(n))
    }

    /// Walk the watched folders and capture anything new or changed (catches
    /// saves made while Crate wasn't running). Returns how many versions were added.
    pub fn scan(&mut self, mut progress: impl FnMut(usize)) -> usize {
        let mut added = 0;
        for (i, f) in find_project_files(&self.index.folders).iter().enumerate() {
            if let Ok(Some(_)) = self.capture(f, "") {
                added += 1;
            }
            if (i + 1) % 25 == 0 {
                progress(i + 1);
            }
        }
        added
    }

    /// True when `f` has the same size and modified time as its newest stored
    /// version, so it can be skipped without reading it.
    pub fn unchanged(&self, f: &Path) -> bool {
        let key = f.to_string_lossy().to_string();
        let (Some(last), Ok(md)) = (self.index.projects.get(&key).and_then(|p| p.versions.last()), std::fs::metadata(f)) else {
            return false;
        };
        let mtime = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
        last.size == md.len() && mtime == Some(last.saved)
    }

    /// Like `scan`, but skips files whose size and modified time match the newest
    /// stored version, so a periodic rescan over SMB doesn't re-read every project.
    pub fn scan_changed(&mut self) -> usize {
        let mut added = 0;
        for f in find_project_files(&self.index.folders) {
            let key = f.to_string_lossy().to_string();
            if let (Some(last), Ok(md)) = (self.index.projects.get(&key).and_then(|p| p.versions.last()), std::fs::metadata(&f)) {
                let mtime = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
                if last.size == md.len() && mtime == Some(last.saved) {
                    continue;
                }
            }
            if let Ok(Some(_)) = self.capture(&f, "") {
                added += 1;
            }
        }
        added
    }

    fn version_mut(&mut self, path: &str, n: u32) -> Result<&mut Version, String> {
        self.index
            .projects
            .get_mut(path)
            .and_then(|p| p.versions.iter_mut().find(|v| v.n == n))
            .ok_or_else(|| "That version doesn't exist any more.".to_string())
    }

    pub fn version(&self, path: &str, n: u32) -> Result<&Version, String> {
        self.index
            .projects
            .get(path)
            .and_then(|p| p.versions.iter().find(|v| v.n == n))
            .ok_or_else(|| "That version doesn't exist any more.".to_string())
    }

    pub fn set_starred(&mut self, path: &str, n: u32, on: bool) -> Result<(), String> {
        self.version_mut(path, n)?.starred = on;
        Ok(())
    }

    pub fn set_note(&mut self, path: &str, n: u32, note: &str) -> Result<(), String> {
        self.version_mut(path, n)?.note = note.trim().to_string();
        Ok(())
    }

    pub fn set_pinned(&mut self, path: &str, on: bool) -> Result<(), String> {
        self.index.projects.get_mut(path).ok_or("Unknown project")?.pinned = on;
        Ok(())
    }

    fn audio_dir(&self) -> PathBuf {
        self.dir.join("audio")
    }

    /// Copy a render into the history and attach it to version `n` (replaces an earlier one).
    pub fn set_audio(&mut self, path: &str, n: u32, src: &Path) -> Result<VersionAudio, String> {
        if !is_audio(src) {
            return Err("Pick an audio file (wav, mp3, flac, ogg, m4a, aiff)".into());
        }
        let bytes = std::fs::read(src).map_err(|e| e.to_string())?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("wav").to_ascii_lowercase();
        let file = format!("{hash}.{ext}");
        let dest = self.audio_dir().join(&file);
        if !dest.exists() {
            std::fs::create_dir_all(self.audio_dir()).map_err(|e| e.to_string())?;
            let tmp = dest.with_extension("tmp");
            std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        }
        let a = VersionAudio {
            name: src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(file.clone()),
            file,
            size: bytes.len() as u64,
            at: now(),
        };
        let v = self
            .index
            .projects
            .get_mut(path)
            .and_then(|p| p.versions.iter_mut().find(|v| v.n == n))
            .ok_or("Unknown version")?;
        v.audio = Some(a.clone());
        self.gc_audio();
        Ok(a)
    }

    pub fn clear_audio(&mut self, path: &str, n: u32) -> Result<(), String> {
        let v = self
            .index
            .projects
            .get_mut(path)
            .and_then(|p| p.versions.iter_mut().find(|v| v.n == n))
            .ok_or("Unknown version")?;
        v.audio = None;
        self.gc_audio();
        Ok(())
    }

    /// Where version `n`'s render is stored.
    pub fn audio_path(&self, path: &str, n: u32) -> Result<PathBuf, String> {
        let a = self.version(path, n)?.audio.as_ref().ok_or("No render on this version")?;
        Ok(self.audio_dir().join(&a.file))
    }

    /// Delete stored renders no version uses any more.
    pub fn gc_audio(&self) {
        let used: HashSet<&str> = self
            .index
            .projects
            .values()
            .flat_map(|p| p.versions.iter().filter_map(|v| v.audio.as_ref().map(|a| a.file.as_str())))
            .collect();
        if let Ok(rd) = std::fs::read_dir(self.audio_dir()) {
            for e in rd.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().to_string();
                if !used.contains(name.as_str()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    pub fn read_version(&self, path: &str, n: u32) -> Result<Vec<u8>, String> {
        let v = self.version(path, n)?;
        self.read_blob(&v.hash)
    }

    /// Write version `n` next to the project as "<name> [v<n>].<ext>" and return that path.
    pub fn export_copy(&self, path: &str, n: u32) -> Result<PathBuf, String> {
        let bytes = self.read_version(path, n)?;
        let p = Path::new(path);
        let dir = p.parent().ok_or("Bad project path")?;
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("project");
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        let mut target = dir.join(format!("{stem} [v{n}].{ext}"));
        let mut k = 2;
        while target.exists() {
            target = dir.join(format!("{stem} [v{n}] ({k}).{ext}"));
            k += 1;
        }
        std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// Put version `n` back as the project file. The current file is captured first,
    /// so nothing is lost. Returns the number of the new "restored" version.
    pub fn make_current(&mut self, path: &str, n: u32) -> Result<Option<u32>, String> {
        let bytes = self.read_version(path, n)?;
        let p = PathBuf::from(path);
        if p.is_file() {
            self.capture(&p, "")?;
        }
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = p.with_extension("crate-restore.tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| format!("Couldn't replace the file (is it open?): {e}"))?;
        self.capture(&p, &format!("Restored from v{n}"))
    }

    /// Move the whole history (index.json + blobs) to `dest` and keep using it there.
    /// Files are copied first and only removed from the old place once everything
    /// arrived, so an interrupted move never loses versions. `progress(done, total)`.
    pub fn move_to(&mut self, dest: &Path, mut progress: impl FnMut(usize, usize)) -> Result<(), String> {
        let old = self.dir.clone();
        let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        };
        std::fs::create_dir_all(dest.join("blobs")).map_err(|e| format!("Can't create {}: {e}", dest.display()))?;
        if same(&old, dest) {
            return Ok(());
        }
        if dest.join("index.json").exists() {
            return Err("That folder already holds a Crate history. Pick an empty folder.".into());
        }
        let total: u64 = walkdir::WalkDir::new(&old).into_iter().filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
        ensure_space_at(dest, total)?;
        let blobs: Vec<PathBuf> = std::fs::read_dir(old.join("blobs"))
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file()).collect())
            .unwrap_or_default();
        let total = blobs.len();
        for (i, b) in blobs.iter().enumerate() {
            let name = b.file_name().unwrap();
            let target = dest.join("blobs").join(name);
            let size = std::fs::metadata(b).map(|m| m.len()).unwrap_or(0);
            let done = std::fs::metadata(&target).map(|m| m.len() == size).unwrap_or(false);
            if !done {
                let tmp = target.with_extension("part");
                std::fs::copy(b, &tmp).map_err(|e| format!("Copying {} failed: {e}", name.to_string_lossy()))?;
                std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
            }
            if (i + 1) % 10 == 0 || i + 1 == total {
                progress(i + 1, total);
            }
        }
        // renders assigned to versions (audio/) move along
        let audio: Vec<PathBuf> = std::fs::read_dir(old.join("audio"))
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file()).collect())
            .unwrap_or_default();
        if !audio.is_empty() {
            std::fs::create_dir_all(dest.join("audio")).map_err(|e| e.to_string())?;
        }
        for a in &audio {
            let target = dest.join("audio").join(a.file_name().unwrap());
            let size = std::fs::metadata(a).map(|m| m.len()).unwrap_or(0);
            if std::fs::metadata(&target).map(|m| m.len() != size).unwrap_or(true) {
                let tmp = target.with_extension("part");
                std::fs::copy(a, &tmp).map_err(|e| format!("Copying a render failed: {e}"))?;
                std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
            }
        }
        self.dir = dest.to_path_buf();
        self.save()?; // index.json now in the new place
        for a in &audio {
            let _ = std::fs::remove_file(a);
        }
        let _ = std::fs::remove_dir(old.join("audio"));
        // everything is safely in the new place: clean up the old one
        for b in &blobs {
            let _ = std::fs::remove_file(b);
        }
        let _ = std::fs::remove_dir(old.join("blobs"));
        let _ = std::fs::remove_file(old.join("index.json"));
        let _ = std::fs::remove_dir(&old);
        Ok(())
    }

    pub fn delete_version(&mut self, path: &str, n: u32) -> Result<(), String> {
        let p = self.index.projects.get_mut(path).ok_or("Unknown project")?;
        p.versions.retain(|v| v.n != n);
        if p.versions.is_empty() {
            self.index.projects.remove(path);
        }
        self.gc();
        Ok(())
    }

    /// Forget a project and its versions (the project file itself is not touched).
    pub fn forget_project(&mut self, path: &str) {
        self.index.projects.remove(path);
        self.gc();
    }

    /// Drop the oldest unstarred versions beyond `keep` per project. The newest
    /// version is always kept.
    pub fn prune(&mut self, keep: usize) {
        for p in self.index.projects.values_mut() {
            let last = p.versions.last().map(|v| v.n);
            let unstarred: Vec<u32> =
                p.versions.iter().filter(|v| !v.starred && Some(v.n) != last).map(|v| v.n).collect();
            let limit = keep.saturating_sub(1);
            if unstarred.len() > limit {
                let drop: HashSet<u32> = unstarred[..unstarred.len() - limit].iter().copied().collect();
                p.versions.retain(|v| !drop.contains(&v.n));
            }
        }
        self.gc();
    }

    /// Delete blobs no version points to.
    pub fn gc(&self) {
        self.gc_audio();
        let used: HashSet<&str> = self
            .index
            .projects
            .values()
            .flat_map(|p| p.versions.iter().map(|v| v.hash.as_str()))
            .collect();
        if let Ok(rd) = std::fs::read_dir(self.dir.join("blobs")) {
            for e in rd.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().to_string();
                let hash = name.split('.').next().unwrap_or("");
                if !used.contains(hash) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    #[test]
    fn damaged_index_comes_back_from_the_backup() {
        let d = std::env::temp_dir().join(format!("crate-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut st = ProjectStore::open(d.clone());
        st.index.folders.push("C:/Music".into());
        st.save().unwrap();
        st.save().unwrap(); // second save leaves the first as .bak
        std::fs::write(d.join("index.json"), b"{ half written").unwrap();
        let back = ProjectStore::open(d.clone());
        assert_eq!(back.index.folders, vec!["C:/Music".to_string()]);
        assert!(d.join("index.json.damaged").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn refuses_writes_that_would_fill_the_disk() {
        let d = std::env::temp_dir();
        assert!(ensure_space_at(&d, 1).is_ok());
        assert!(ensure_space_at(&d, u64::MAX / 4).is_err());
    }
}

#[cfg(test)]
mod media_tests {
    use super::*;
    #[test]
    fn finds_bounces_and_stems() {
        let d = std::env::temp_dir().join(format!("crate-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Doom stems")).unwrap();
        let w = |p: PathBuf| std::fs::write(p, vec![0u8; 2048]).unwrap();
        std::fs::write(d.join("Doom.flp"), b"x").unwrap();
        w(d.join("Doom.wav"));
        w(d.join("Doom (2).mp3"));
        w(d.join("Doom_Kick.wav"));
        w(d.join("Other.wav"));
        w(d.join("Doom stems").join("Bass.wav"));
        let m = find_media(&d.join("Doom.flp"));
        let names: Vec<_> = m.bounces.iter().map(|b| b.name.as_str()).collect();
        assert!(names.contains(&"Doom.wav") && names.contains(&"Doom (2).mp3") && names.len() == 2, "{names:?}");
        // newest set in one folder: either the loose Doom_* files or the stems folder
        assert!(!m.stems.is_empty());
        assert!(m.stems.iter().all(|s| s.name != "Other.wav" && s.name != "Doom.wav"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod tests {
    /// FL 2026 project that used to lose all channels: CRATE_FLP_FL26=path cargo test fl26
    #[test]
    fn fl26_header_resync() {
        let Ok(p) = std::env::var("CRATE_FLP_FL26") else { return };
        let b = std::fs::read(p).unwrap();
        let f = parse_flp(&b).unwrap();
        eprintln!("version {:?} tempo {:?} plugins {} samples {} channels {}", f.fl_version, f.tempo, f.plugins.len(), f.samples.len(), f.channels.len());
        eprintln!("{:?}", f.plugins);
        assert!(f.plugins.len() > 5 && f.samples.len() > 10);
    }

    use super::*;

    fn text_event(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![id];
        let mut len = payload.len();
        loop {
            let mut b = (len & 0x7f) as u8;
            len >>= 7;
            if len > 0 {
                b |= 0x80;
            }
            v.push(b);
            if len == 0 {
                break;
            }
        }
        v.extend_from_slice(payload);
        v
    }
    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect()
    }
    #[test]
    fn later_id_199_garbage_is_not_the_version() {
        let mut b = fake_flp(150_000, &[]);
        // a second id-199 event with binary junk, like newer FL files have
        let junk = [0x5d, 0x01, 0x40, 0x40, 0x9a, 0x00, 0x3f, 0x41];
        b.push(199);
        b.push(junk.len() as u8);
        b.extend_from_slice(&junk);
        let i = parse_flp(&b).unwrap();
        assert!(i.fl_version.as_deref().map_or(true, |v| v.chars().all(|c| c.is_ascii_digit() || c == '.')));
    }

    fn fake_flp(tempo: u32, samples: &[&str]) -> Vec<u8> {
        let mut ev = vec![];
        ev.extend(text_event(199, b"21.2.3.4430\0"));
        ev.push(156);
        ev.extend((tempo * 1000).to_le_bytes());
        ev.extend([9u8, 1]); // a BYTE event we ignore
        ev.extend(text_event(194, &utf16("Drop That")));
        for s in samples {
            ev.extend(text_event(196, &utf16(s)));
        }
        ev.extend(text_event(201, &utf16("Fruity Wrapper")));
        let mut vst = 10u32.to_le_bytes().to_vec();
        for (id, val) in [(51u32, &b"ABCD"[..]), (54, b"Serum")] {
            vst.extend(id.to_le_bytes());
            vst.extend((val.len() as u64).to_le_bytes());
            vst.extend(val);
        }
        ev.extend(text_event(213, &vst));
        ev.extend(text_event(203, &utf16("Lead Screech")));
        ev.extend(text_event(201, &utf16("Fruity Limiter")));
        ev.extend(text_event(201, &utf16("Fruity Limiter")));
        let mut f = b"FLhd".to_vec();
        f.extend(6u32.to_le_bytes());
        f.extend([0, 0, 4, 0, 96, 0]);
        f.extend(b"FLdt");
        f.extend((ev.len() as u32).to_le_bytes());
        f.extend(ev);
        f
    }

    #[test]
    fn parses_flp() {
        let long = format!("C:\\Splice\\{}.wav", "x".repeat(200)); // >127 bytes → 2-byte length
        let f = fake_flp(150, &["C:\\Splice\\Kick.wav", &long, "c:\\splice\\kick.wav"]);
        let i = parse_flp(&f).unwrap();
        assert_eq!(i.fl_version.as_deref(), Some("21.2.3.4430"));
        assert_eq!(i.tempo, Some(150.0));
        assert_eq!(i.title.as_deref(), Some("Drop That"));
        assert_eq!(i.samples, vec!["C:\\Splice\\Kick.wav".to_string(), long]);
        assert_eq!(i.plugins, vec!["Serum".to_string(), "Fruity Limiter".to_string()]);
        assert_eq!(i.channels[0], FlpChannel { name: "Lead Screech".into(), plugin: "Serum".into(), external: true });
        assert_eq!(i.channels[1].plugin, "Fruity Limiter");
        assert!(!i.channels[1].external);
        assert!(parse_flp(b"not a project").is_none());
    }

    #[test]
    fn ignores_backups() {
        assert!(is_project_file(Path::new("/p/Song.flp")));
        assert!(is_project_file(Path::new("/p/Song.ALS")));
        assert!(!is_project_file(Path::new("/p/Song (autosave).flp")));
        assert!(!is_project_file(Path::new("/p/Backup/Song.flp")));
        assert!(!is_project_file(Path::new("/p/Song (overwritten at 3h12).flp")));
        assert!(!is_project_file(Path::new("/p/Song.wav")));
        assert!(is_project_file(Path::new("/backups/FL/Song.flp")));
    }

    #[test]
    fn versions_star_restore_prune() {
        let tmp = std::env::temp_dir().join(format!("crate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let work = tmp.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let song = work.join("Song.flp");
        let key = song.to_string_lossy().to_string();
        let mut st = ProjectStore::open(tmp.join("store"));
        st.index.folders.push(work.to_string_lossy().into());

        std::fs::write(&song, fake_flp(150, &["a.wav"])).unwrap();
        assert_eq!(st.capture(&song, "").unwrap(), Some(1));
        assert_eq!(st.capture(&song, "").unwrap(), None, "unchanged → no new version");
        assert!(st.unchanged(&song), "same size + time → rescan skips it without reading");
        assert!(!st.unchanged(&work.join("New.flp")), "unknown file is never skipped");
        std::fs::write(&song, fake_flp(155, &["a.wav", "b.wav"])).unwrap();
        assert_eq!(st.scan(|_| {}), 1);
        std::fs::write(&song, fake_flp(160, &["b.wav"])).unwrap();
        st.capture(&song, "").unwrap();
        assert_eq!(st.index.projects[&key].versions.len(), 3);

        st.set_starred(&key, 1, true).unwrap();
        st.set_note(&key, 1, "  the good one ").unwrap();
        assert_eq!(st.version(&key, 1).unwrap().note, "the good one");

        let copy = st.export_copy(&key, 2).unwrap();
        assert!(copy.ends_with("Song [v2].flp"));
        assert_eq!(parse_flp(&std::fs::read(&copy).unwrap()).unwrap().tempo, Some(155.0));
        assert!(!is_project_file(&work.join("Backup/x.flp")));

        // restore v1: current (v3) is already stored, so the restore becomes v4
        assert_eq!(st.make_current(&key, 1).unwrap(), Some(4));
        assert_eq!(parse_flp(&std::fs::read(&song).unwrap()).unwrap().tempo, Some(150.0));
        assert_eq!(st.index.projects[&key].versions.last().unwrap().note, "Restored from v1");

        // keep 1 unstarred: v1 (starred) + v4 (newest) survive
        st.prune(1);
        let ns: Vec<u32> = st.index.projects[&key].versions.iter().map(|v| v.n).collect();
        assert_eq!(ns, vec![1, 4]);
        let blobs = std::fs::read_dir(tmp.join("store/blobs")).unwrap().count();
        assert_eq!(blobs, 1, "v1 and v4 share content; others collected");
        // an old-style raw copy is compressed by compact() and still readable
        let h = st.version(&key, 1).unwrap().hash.clone();
        let raw = st.read_version(&key, 1).unwrap();
        std::fs::remove_file(tmp.join("store/blobs").join(format!("{h}.zst"))).unwrap();
        std::fs::write(tmp.join("store/blobs").join(&h), &raw).unwrap();
        assert_eq!(st.read_version(&key, 1).unwrap(), raw);
        assert_eq!(st.compact(|_, _| {}).0, 1);
        assert!(!tmp.join("store/blobs").join(&h).exists());
        assert_eq!(st.read_version(&key, 1).unwrap(), raw);

        st.save().unwrap();
        st.move_to(&tmp.join("moved"), |_, _| {}).unwrap();
        assert!(!tmp.join("store/index.json").exists(), "old place cleaned up");
        assert_eq!(st.read_version(&key, 1).unwrap(), std::fs::read(&song).unwrap());
        assert!(st.move_to(&tmp.join("moved"), |_, _| {}).is_ok(), "moving to the same folder is a no-op");
        let again = ProjectStore::open(tmp.join("moved"));
        assert_eq!(again.index.projects[&key].versions.len(), 2);
        assert_eq!(again.view().projects.len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
