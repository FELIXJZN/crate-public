//! Crate desktop app: version history of your DAW projects (every save is kept)
//! and Crate Collab (send versions to collaborators, get theirs back).

mod applog;
mod cache;
mod collab;
mod presence;
mod projects;

use std::path::Path;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
async fn pick_folder(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .set_title("Pick a folder with your projects")
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    if !Path::new(&path).exists() {
        return Err(format!("File not found on this computer: {path}"));
    }
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[tauri::command]
fn get_autostart(app: tauri::AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn set_autostart(app: tauri::AppHandle, on: bool) -> Result<bool, String> {
    let al = app.autolaunch();
    if on { al.enable() } else { al.disable() }.map_err(|e| e.to_string())?;
    Ok(al.is_enabled().unwrap_or(on))
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Crate", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Crate", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Crate — logging project saves")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Switch between the Stable and Demo builds right away: fetch that channel's newest
/// build and install it over this one, even when it's an older version (back to Stable
/// after a test build). The installer replaces the app in place, so there's always one
/// Crate; settings, history and sign-in stay. Returns the installed version, or None if
/// this already is that build. The app restarts itself afterwards (from JS).
#[tauri::command]
async fn switch_channel(
    app: tauri::AppHandle,
    channel: String,
    on_event: tauri::ipc::Channel<serde_json::Value>,
) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let ch = if channel == "demo" { "demo" } else { "stable" };
    let updater = app
        .updater_builder()
        .header("X-Crate-Channel", ch)
        .map_err(|e| e.to_string())?
        // any different version counts, so going back to an older Stable works too
        .version_comparator(|current, remote| remote.version != current)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let version = update.version.clone();
    let mut got: u64 = 0;
    update
        .download_and_install(
            |chunk, total| {
                got += chunk as u64;
                let _ = on_event.send(serde_json::json!({ "got": got, "total": total }));
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(version))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch just brings the running Crate to the front.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            applog::init(app.handle());
            projects::init(app.handle())?;
            collab::init(app.handle())?;
            // Discord Rich Presence (built in; does nothing if Discord isn't running)
            presence::start(collab::server_url(app.handle()));
            setup_tray(app)?;
            // Started with Windows (--hidden): stay in the tray and just log saves.
            if !std::env::args().any(|a| a == "--hidden") {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, ev| {
            if let WindowEvent::CloseRequested { api, .. } = ev {
                if projects::background_enabled(w.app_handle()) {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            switch_channel,
            pick_folder,
            reveal,
            get_autostart,
            set_autostart,
            projects::projects_get,
            projects::project_media,
            projects::version_set_audio,
            projects::version_clear_audio,
            projects::version_audio_path,
            projects::version_audio,
            projects::audio_file,
            projects::audio_peaks,
            cache::audio_cache_get,
            applog::app_log,
            applog::app_log_path,
            cache::audio_cache_fill,
            cache::audio_cache_info,
            cache::audio_cache_clear,
            projects::pick_audio,
            projects::pick_image,
            collab::collab_push_audio,
            collab::collab_push_version_stems,
            collab::collab_set_cover,
            projects::projects_add_folder,
            projects::projects_remove_folder,
            projects::projects_rescan,
            projects::version_star,
            projects::version_note,
            projects::project_pin,
            projects::version_open_copy,
            projects::version_make_current,
            projects::version_delete,
            projects::project_forget,
            projects::project_open,
            projects::projects_settings,
            projects::projects_move_storage,
            collab::collab_status,
            collab::collab_login_start,
            collab::collab_login_poll,
            collab::collab_logout,
            collab::collab_call,
            collab::collab_link,
            collab::collab_push_version,
            collab::collab_push_package,
            collab::collab_pull_version,
            collab::collab_pull_stem,
            collab::collab_push_stems,
            collab::collab_pick_files,
            collab::collab_missing_plugins,
            presence::presence_config,
            presence::presence_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running Crate");
}

/// Run the calling (background) thread below normal priority, so scans,
/// compression and the Discord check never compete with FL Studio or the desktop.
pub(crate) fn low_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        // background mode also lowers disk and memory priority, not just CPU
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}
