//! Project versions on the desktop: watches DAW project folders and keeps a copy
//! of every save (like Splice Studio did). The logic lives in crate-core; this
//! file wires it to a file watcher, a background scan and Tauri commands.

use crate_core::projects::{find_project_files, is_project_file, ProjectStore, ProjectsView};
use notify_debouncer_mini::{
    new_debouncer, notify::RecommendedWatcher, notify::RecursiveMode, DebounceEventResult, Debouncer,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct Projects {
    pub store: Mutex<ProjectStore>,
    watcher: Mutex<Option<Debouncer<RecommendedWatcher>>>,
    /// Held while compressing or moving the history, so the two never overlap.
    maintenance: Mutex<()>,
}

#[derive(Serialize, Clone)]
struct Captured {
    path: String,
    name: String,
    n: u32,
}

/// FL Studio's default project folder(s) on this computer, if they exist.
fn default_folders(app: &AppHandle) -> Vec<PathBuf> {
    let Ok(docs) = app.path().document_dir() else { return vec![] };
    [
        docs.join("Image-Line").join("FL Studio").join("Projects"),
        docs.join("Image-Line").join("Data").join("FL Studio").join("Projects"),
    ]
    .into_iter()
    .filter(|p| p.is_dir())
    .collect()
}

/// The history can live anywhere (e.g. D:\\Crate\\history); this small file in the
/// app data folder remembers where.
fn location_file(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("projects-location.txt"))
}

pub fn init(app: &AppHandle) -> Result<(), String> {
    let default = app.path().app_data_dir().map_err(|e| e.to_string())?.join("projects");
    let dir = std::fs::read_to_string(location_file(app)?)
        .ok()
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| p.join("index.json").exists())
        .unwrap_or(default);
    let mut store = ProjectStore::open(dir);
    // versions an older Crate couldn't read (FL Studio 2026 files): read them again
    if store.reparse_broken() > 0 {
        let _ = store.save();
    }
    if !store.index.initialized {
        store.index.initialized = true;
        for f in default_folders(app) {
            store.index.folders.push(f.to_string_lossy().to_string());
        }
        store.save()?;
    }
    app.manage(Projects { store: Mutex::new(store), watcher: Mutex::new(None), maintenance: Mutex::new(()) });
    restart_watcher(app);
    background_scan(app.clone());
    background_compact(app.clone());

    // Fallback for network shares where change events can get lost: rescan every 10 min.
    let a = app.clone();
    std::thread::spawn(move || {
        crate::low_priority();
        loop {
            std::thread::sleep(Duration::from_secs(600));
            scan_now(&a);
        }
    });
    Ok(())
}

/// Capture one file, retrying once if the DAW is still writing it.
fn capture_file(app: &AppHandle, path: &Path) {
    let state = app.state::<Projects>();
    for attempt in 0..2 {
        let res = {
            let mut st = state.store.lock().unwrap();
            if !st.watches(path) {
                return;
            }
            st.capture(path, "").map(|n| (n, st.index.projects.get(&*path.to_string_lossy()).map(|p| p.name.clone())))
        };
        match res {
            Ok((Some(n), name)) => {
                let _ = state.store.lock().unwrap().save();
                let name = name.unwrap_or_default();
                if let Some(tray) = app.tray_by_id("main") {
                    let _ = tray.set_tooltip(Some(format!("Crate — saved {name} v{n}")));
                }
                crate::presence::saw_save(&name, n);
                let _ = app.emit("project-captured", Captured { path: path.to_string_lossy().into(), name, n });
                return;
            }
            Ok((None, _)) => return,
            Err(e) if attempt == 0 => {
                eprintln!("capture failed, retrying: {e}");
                std::thread::sleep(Duration::from_millis(1500));
            }
            Err(e) => eprintln!("capture failed: {e}"),
        }
    }
}

pub fn restart_watcher(app: &AppHandle) {
    let state = app.state::<Projects>();
    let folders = state.store.lock().unwrap().index.folders.clone();
    let mut slot = state.watcher.lock().unwrap();
    *slot = None; // drop the old watcher first
    let a = app.clone();
    let deb = new_debouncer(Duration::from_secs(2), move |res: DebounceEventResult| {
        let Ok(events) = res else { return };
        let mut paths: Vec<PathBuf> = events.into_iter().map(|e| e.path).collect();
        paths.sort();
        paths.dedup();
        for p in paths {
            if p.is_file() && is_project_file(&p) {
                capture_file(&a, &p);
            }
        }
    });
    let Ok(mut deb) = deb else { return };
    for f in &folders {
        if let Err(e) = deb.watcher().watch(Path::new(f), RecursiveMode::Recursive) {
            eprintln!("can't watch {f}: {e}");
        }
    }
    *slot = Some(deb);
}

/// Walk the folders (without holding the lock) and capture anything changed.
fn scan_now(app: &AppHandle) -> usize {
    let state = app.state::<Projects>();
    let folders = state.store.lock().unwrap().index.folders.clone();
    let files = find_project_files(&folders);
    let total = files.len();
    let mut added = 0;
    for (i, f) in files.iter().enumerate() {
        // Same size + modified time as the last copy: skip without reading it.
        // (Before 0.6.9 every project was read and hashed again on every rescan.)
        if state.store.lock().unwrap().unchanged(f) {
            continue;
        }
        let got = {
            let mut st = state.store.lock().unwrap();
            st.capture(f, "").map(|r| r.map(|n| (n, st.index.projects.get(&*f.to_string_lossy()).map(|p| p.name.clone()))))
        };
        if let Ok(Some((n, name))) = got {
            added += 1;
            // Saves on network drives (S:) often only show up here, not in the watcher:
            // still tell Discord when the save is recent.
            let recent = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(false, |e| e.as_secs() < 45 * 60);
            if recent {
                crate::presence::saw_save(&name.unwrap_or_default(), n);
            }
        }
        if (i + 1) % 20 == 0 {
            let _ = app.emit("projects-scan", (i + 1, total));
        }
        std::thread::yield_now();
    }
    let _ = state.store.lock().unwrap().save();
    // only when something new came in: an empty rescan used to redraw the whole app
    if added > 0 {
        let _ = app.emit("projects-changed", added);
    }
    added
}

/// Compress copies stored by older Crate versions (once; quick no-op afterwards).
/// Works on its own handle to the folder so the app stays responsive meanwhile.
fn background_compact(app: AppHandle) {
    std::thread::spawn(move || {
        crate::low_priority();
        std::thread::sleep(Duration::from_secs(90)); // let Windows and the app finish starting first
        let state = app.state::<Projects>();
        let _guard = state.maintenance.lock().unwrap();
        let dir = state.store.lock().unwrap().dir.clone();
        let worker = ProjectStore { dir, index: Default::default() };
        let (n, saved) = worker.compact(|done, total| {
            let _ = app.emit("projects-compacting", (done, total));
        });
        if n > 0 {
            let _ = app.emit("projects-compacted", (n, saved));
        }
    });
}

fn background_scan(app: AppHandle) {
    std::thread::spawn(move || {
        crate::low_priority();
        std::thread::sleep(Duration::from_secs(20)); // don't compete with startup
        scan_now(&app);
    });
}

pub fn background_enabled(app: &AppHandle) -> bool {
    app.try_state::<Projects>()
        .map(|s| s.store.lock().unwrap().index.settings.background)
        .unwrap_or(false)
}

// ------------------------------------------------------------------ commands

type R<T> = Result<T, String>;

fn saved(st: &ProjectStore) -> R<ProjectsView> {
    st.save()?;
    Ok(st.view())
}

#[tauri::command]
pub fn projects_get(state: State<Projects>) -> ProjectsView {
    state.store.lock().unwrap().view()
}

#[tauri::command]
pub fn projects_add_folder(app: AppHandle, path: String) -> R<ProjectsView> {
    if !Path::new(&path).is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    let view = {
        let state = app.state::<Projects>();
        let mut st = state.store.lock().unwrap();
        if st.index.folders.iter().any(|f| Path::new(f) == Path::new(&path)) {
            return Err("That folder is already watched.".into());
        }
        st.index.folders.push(path);
        saved(&st)?
    };
    restart_watcher(&app);
    background_scan(app);
    Ok(view)
}

#[tauri::command]
pub fn projects_remove_folder(app: AppHandle, path: String, forget: bool) -> R<ProjectsView> {
    let view = {
        let state = app.state::<Projects>();
        let mut st = state.store.lock().unwrap();
        st.index.folders.retain(|f| f != &path);
        if forget {
            let gone: Vec<String> =
                st.index.projects.keys().filter(|p| Path::new(p).starts_with(&path)).cloned().collect();
            for p in gone {
                st.forget_project(&p);
            }
        }
        saved(&st)?
    };
    restart_watcher(&app);
    Ok(view)
}

#[tauri::command]
pub async fn projects_rescan(app: AppHandle) -> R<usize> {
    tauri::async_runtime::spawn_blocking(move || scan_now(&app)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn version_star(state: State<Projects>, path: String, n: u32, on: bool) -> R<()> {
    let mut st = state.store.lock().unwrap();
    st.set_starred(&path, n, on)?;
    st.save()
}

#[tauri::command]
pub fn version_note(state: State<Projects>, path: String, n: u32, note: String) -> R<()> {
    let mut st = state.store.lock().unwrap();
    st.set_note(&path, n, &note)?;
    st.save()
}

#[tauri::command]
pub fn project_pin(state: State<Projects>, path: String, on: bool) -> R<()> {
    let mut st = state.store.lock().unwrap();
    st.set_pinned(&path, on)?;
    st.save()
}

/// Save version n as "<name> [vN].ext" next to the project and open it in the DAW.
#[tauri::command]
pub fn version_open_copy(state: State<Projects>, path: String, n: u32, open: bool) -> R<String> {
    let target = state.store.lock().unwrap().export_copy(&path, n)?;
    let t = target.to_string_lossy().to_string();
    if open {
        tauri_plugin_opener::open_path(&t, None::<&str>).map_err(|e| e.to_string())?;
    }
    Ok(t)
}

#[tauri::command]
pub fn version_make_current(state: State<Projects>, path: String, n: u32) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.make_current(&path, n)?;
    saved(&st)
}

#[tauri::command]
pub fn version_delete(state: State<Projects>, path: String, n: u32) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.delete_version(&path, n)?;
    saved(&st)
}

#[tauri::command]
pub fn project_forget(state: State<Projects>, path: String) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.forget_project(&path);
    saved(&st)
}

/// Open the current project file in its DAW.
#[tauri::command]
pub fn project_open(path: String) -> R<()> {
    if !Path::new(&path).is_file() {
        return Err(format!("The project file is gone: {path}. Use “Make current” on a version to bring it back."));
    }
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|e| e.to_string())
}

/// Move the history to another folder (copies first, then removes the old copy).
#[tauri::command]
pub async fn projects_move_storage(app: AppHandle, dest: String) -> R<ProjectsView> {
    let dest = PathBuf::from(dest.trim());
    if !dest.is_absolute() {
        return Err("Pick a full folder path, e.g. D:\\Crate\\history".into());
    }
    let a = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = a.state::<Projects>();
        let _guard = state.maintenance.lock().unwrap();
        let mut st = state.store.lock().unwrap();
        st.move_to(&dest, |done, total| {
            let _ = a.emit("projects-moving", (done, total));
        })?;
        std::fs::write(location_file(&a)?, dest.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        Ok(st.view())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn projects_settings(state: State<Projects>, keep_unstarred: usize, background: bool) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.index.settings.keep_unstarred = keep_unstarred;
    st.index.settings.background = background;
    if keep_unstarred > 0 {
        st.prune(keep_unstarred);
    }
    saved(&st)
}

// ------------------------------------------------------------------ renders and stems

/// Renders and exported stems found next to a project file.
#[tauri::command]
pub fn project_media(path: String) -> crate_core::projects::Media {
    crate_core::projects::find_media(Path::new(&path))
}

/// Keep a copy of a render on version `n` (FL overwrites the render file every time).
#[tauri::command]
pub fn version_set_audio(state: State<Projects>, path: String, n: u32, file: String) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.set_audio(&path, n, Path::new(&file))?;
    saved(&st)
}

#[tauri::command]
pub fn version_clear_audio(state: State<Projects>, path: String, n: u32) -> R<ProjectsView> {
    let mut st = state.store.lock().unwrap();
    st.clear_audio(&path, n)?;
    saved(&st)
}

/// Where a version's stored render is (for sending it to collab).
#[tauri::command]
pub fn version_audio_path(state: State<Projects>, path: String, n: u32) -> R<String> {
    Ok(state.store.lock().unwrap().audio_path(&path, n)?.to_string_lossy().to_string())
}

/// The bytes of a version's render, for the player in the app.
#[tauri::command]
pub fn version_audio(state: State<Projects>, path: String, n: u32) -> R<tauri::ipc::Response> {
    let p = state.store.lock().unwrap().audio_path(&path, n)?;
    std::fs::read(&p).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

/// The bytes of an audio file on this PC (a render or stem next to a project), for playing.
/// Only audio files, up to 1 GB.
#[tauri::command]
pub fn audio_file(path: String) -> R<tauri::ipc::Response> {
    let p = Path::new(&path);
    if !crate_core::projects::is_audio(p) {
        return Err("Not an audio file".into());
    }
    let len = std::fs::metadata(p).map_err(|e| e.to_string())?.len();
    if len > 1024 * 1024 * 1024 {
        return Err("That file is too big to play here".into());
    }
    std::fs::read(p).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pick_audio(app: AppHandle, multiple: bool) -> Vec<String> {
    use tauri_plugin_dialog::DialogExt;
    let d = app.dialog().file().set_title(if multiple { "Pick the stems" } else { "Pick the render" }).add_filter("Audio", &crate_core::projects::AUDIO_EXTS);
    let picked = if multiple { d.blocking_pick_files().unwrap_or_default() } else { d.blocking_pick_file().into_iter().collect() };
    picked.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()).collect()
}

#[tauri::command]
pub async fn pick_image(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    app.dialog()
        .file()
        .set_title("Pick the cover art")
        .add_filter("Pictures", &["jpg", "jpeg", "png", "webp"])
        .blocking_pick_file()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

/// Waveform + length of a WAV file, read straight from disk (much lighter than decoding it
/// in the app: no 34 × 40 MB in memory to draw stems). Other formats: Err → the app decodes.
#[tauri::command]
pub async fn audio_peaks(path: String) -> R<(f64, Vec<u8>)> {
    tauri::async_runtime::spawn_blocking(move || wav_peaks(Path::new(&path), 400))
        .await
        .map_err(|e| e.to_string())?
}

pub fn wav_peaks(path: &Path, bars: usize) -> R<(f64, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = [0u8; 12];
    f.read_exact(&mut h).map_err(|e| e.to_string())?;
    if &h[0..4] != b"RIFF" || &h[8..12] != b"WAVE" {
        return Err("not a wav".into());
    }
    let (mut fmt, mut channels, mut bits, mut rate) = (0u16, 0u16, 0u16, 0u32);
    loop {
        let mut ch = [0u8; 8];
        f.read_exact(&mut ch).map_err(|_| "no data chunk".to_string())?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        match &ch[0..4] {
            b"fmt " => {
                let mut b = vec![0u8; size as usize];
                f.read_exact(&mut b).map_err(|e| e.to_string())?;
                fmt = u16::from_le_bytes([b[0], b[1]]);
                channels = u16::from_le_bytes([b[2], b[3]]);
                rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                bits = u16::from_le_bytes([b[14], b[15]]);
                if fmt == 0xFFFE && b.len() >= 26 {
                    fmt = u16::from_le_bytes([b[24], b[25]]); // WAVE_FORMAT_EXTENSIBLE: real format in the GUID
                }
                if size % 2 == 1 {
                    f.seek(SeekFrom::Current(1)).ok();
                }
            }
            b"data" => {
                if channels == 0 || rate == 0 || !(fmt == 1 && [16, 24, 32].contains(&bits) || fmt == 3 && bits == 32) {
                    return Err("unsupported wav".into());
                }
                let bps = (bits / 8) as u64;
                let frame = bps * channels as u64;
                let frames = size / frame;
                let duration = frames as f64 / rate as f64;
                let bars = bars.max(1);
                let per = (frames / bars as u64).max(1);
                let mut vals = vec![0f32; bars];
                let mut buf = vec![0u8; (per * frame) as usize];
                // read a slice of every bar (whole file for short ones), only channel 0
                let step = ((per / 2048).max(1)) as usize; // ~2k samples per bar is plenty
                for (i, v) in vals.iter_mut().enumerate() {
                    let n = f.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    let mut m = 0f32;
                    let mut k = 0usize;
                    while k * frame as usize + bps as usize <= n {
                        let o = k * frame as usize;
                        let s = match (fmt, bits) {
                            (1, 16) => i16::from_le_bytes([buf[o], buf[o + 1]]) as f32 / 32768.0,
                            (1, 24) => (i32::from_le_bytes([0, buf[o], buf[o + 1], buf[o + 2]]) >> 8) as f32 / 8388608.0,
                            (1, 32) => i32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]) as f32 / 2147483648.0,
                            _ => f32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]),
                        };
                        m = m.max(s.abs());
                        k += step;
                    }
                    *v = m;
                    let _ = i;
                }
                let max = vals.iter().cloned().fold(0f32, f32::max);
                let peaks = vals.iter().map(|v| if max > 0.0 { ((v / max) * 255.0).round() as u8 } else { 0 }).collect();
                return Ok((duration, peaks));
            }
            _ => {
                f.seek(SeekFrom::Current((size + size % 2) as i64)).map_err(|e| e.to_string())?;
            }
        }
    }
}

#[cfg(test)]
mod peak_tests {
    #[test]
    fn reads_a_wav() {
        let p = std::env::temp_dir().join("crate-peaks-test.wav");
        let rate = 8000u32;
        let n = rate as usize; // 1 s mono 16-bit: silent first half, loud second half
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n as u32 * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n as u32 * 2).to_le_bytes());
        for i in 0..n {
            let v: i16 = if i < n / 2 { 0 } else { 16000 };
            b.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&p, b).unwrap();
        let (d, pk) = super::wav_peaks(&p, 10).unwrap();
        assert!((d - 1.0).abs() < 0.01);
        assert_eq!(pk.len(), 10);
        assert_eq!(pk[0], 0);
        assert_eq!(pk[9], 255);
        let _ = std::fs::remove_file(p);
    }
}
