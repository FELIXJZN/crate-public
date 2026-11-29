//! A small log file (crate.log in the app's log folder) for crashes and errors, so a problem
//! on someone else's Windows 10/11 PC can be traced: Settings → "Open the log folder".
//! Kept under ~1 MB (the older half is dropped).

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn init(app: &AppHandle) {
    let Ok(dir) = app.path().app_log_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let _ = FILE.set(dir.join("crate.log"));
    line(&format!("start Crate {} on {} {}", app.package_info().version, std::env::consts::OS, std::env::consts::ARCH));
    // a panic anywhere ends up in the log, with where it happened
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        line(&format!("PANIC {info}"));
        prev(info);
    }));
}

pub fn line(msg: &str) {
    let Some(p) = FILE.get() else { return };
    if std::fs::metadata(p).map(|m| m.len() > 1024 * 1024).unwrap_or(false) {
        if let Ok(old) = std::fs::read(p) {
            let _ = std::fs::write(p, &old[old.len() / 2..]);
        }
    }
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{ts} {}", msg.replace('\n', " | "));
    }
}

/// Errors from the app's screens (window.onerror / unhandled promise rejections).
#[tauri::command]
pub fn app_log(msg: String) {
    line(&format!("ui: {}", msg.chars().take(2000).collect::<String>()));
}

/// Where the log is, for "Open the log folder".
#[tauri::command]
pub fn app_log_path() -> Option<String> {
    FILE.get().map(|p| p.to_string_lossy().to_string())
}
