//! Audio cache: bounces and stems from Crate Collab are kept on disk by their hash, so
//! playing them again (or after a restart) costs nothing. Least recently used files go first
//! once the cache is over its size. A file is only kept when its contents match its hash.

use crate::collab::Collab;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::SystemTime;
use tauri::{AppHandle, Manager, State};

type R<T> = Result<T, String>;

const DEFAULT_LIMIT_GB: f64 = 4.0;

fn dir(app: &AppHandle) -> R<PathBuf> {
    let d = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("audio");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

fn valid(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Mark as just used (the eviction order).
fn touch(p: &PathBuf) {
    if let Ok(f) = std::fs::File::options().write(true).open(p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// The cached file's bytes, or Err("miss").
#[tauri::command]
pub fn audio_cache_get(app: AppHandle, hash: String) -> R<tauri::ipc::Response> {
    if !valid(&hash) {
        return Err("miss".into());
    }
    let p = dir(&app)?.join(&hash);
    match std::fs::read(&p) {
        Ok(b) => {
            touch(&p);
            Ok(tauri::ipc::Response::new(b))
        }
        Err(_) => Err("miss".into()),
    }
}

/// Download `url` into the cache under `hash` (checked), then trim the cache to its size.
#[tauri::command]
pub async fn audio_cache_fill(app: AppHandle, c: State<'_, Collab>, hash: String, url: String, limit_gb: Option<f64>) -> R<bool> {
    if !valid(&hash) {
        return Err("bad hash".into());
    }
    let d = dir(&app)?;
    let target = d.join(&hash);
    if target.exists() {
        touch(&target);
        return Ok(true);
    }
    let bytes = c.client().get(&url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
    crate_core::projects::ensure_space_at(&d, bytes.len() as u64)?;
    if format!("{:x}", Sha256::digest(&bytes)) != hash.to_lowercase() {
        return Err("download didn't match its hash; not kept".into());
    }
    let tmp = d.join(format!("{hash}.part"));
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    trim(&d, limit_gb.unwrap_or(DEFAULT_LIMIT_GB));
    Ok(true)
}

fn entries(d: &PathBuf) -> Vec<(PathBuf, u64, SystemTime)> {
    std::fs::read_dir(d)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    m.is_file().then(|| (e.path(), m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Delete least recently used files until the cache fits.
fn trim(d: &PathBuf, limit_gb: f64) {
    trim_bytes(d, (limit_gb.max(0.2) * 1024.0 * 1024.0 * 1024.0) as u64);
}

fn trim_bytes(d: &PathBuf, limit: u64) {
    let mut list = entries(d);
    let mut total: u64 = list.iter().map(|e| e.1).sum();
    list.sort_by_key(|e| e.2); // oldest use first
    for (p, len, _) in list {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

/// (bytes used, files)
#[tauri::command]
pub fn audio_cache_info(app: AppHandle) -> R<(u64, usize)> {
    let list = entries(&dir(&app)?);
    Ok((list.iter().map(|e| e.1).sum(), list.len()))
}

#[tauri::command]
pub fn audio_cache_clear(app: AppHandle) -> R<usize> {
    let mut n = 0;
    for (p, _, _) in entries(&dir(&app)?) {
        if std::fs::remove_file(p).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trims_least_recently_used_first() {
        let d = std::env::temp_dir().join(format!("crate-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mb = vec![0u8; 1024 * 1024];
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let p = d.join(name);
            std::fs::write(&p, &mb).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64)).unwrap();
        }
        trim_bytes(&d, 2 * 1024 * 1024 + 10); // room for two: the least recently used goes
        let mut names: Vec<String> = entries(&d).iter().map(|e| e.0.file_name().unwrap().to_string_lossy().to_string()).collect();
        names.sort();
        assert_eq!(names, vec!["mid", "new"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
