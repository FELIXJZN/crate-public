//! Discord Rich Presence, built into Crate: while you're saving an FL project, your Discord
//! status shows "Working on <project> · v12". Nothing to install: it talks to the Discord
//! desktop app on this PC (if it's running). The Discord app id comes from the Crate server
//! (/collab/api/health → discord_app), so it works for everyone who uses Crate.
//!
//! A background thread keeps it up to date; it clears the status after a while without saves.

use discord_rich_presence::{
    activity::{Activity, Assets, Button, Timestamps},
    DiscordIpc, DiscordIpcClient,
};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// No save for this long = you're not working on it anymore.
const IDLE_SECS: u64 = 45 * 60;
const SITE: &str = "https://crate.example.com/collab/";
/// Re-send the status this often, so it survives Discord restarts.
const REFRESH_SECS: u64 = 5 * 60;

struct State {
    enabled: bool,
    show_names: bool,
    /// project name, version, when this session started, last save
    current: Option<(String, u32, u64, u64)>,
}

static STATE: Mutex<State> = Mutex::new(State { enabled: true, show_names: true, current: None });
/// What the Settings screen shows ("Connected to Discord", "Discord isn't running", …).
static STATUS: Mutex<String> = Mutex::new(String::new());

fn set_status(s: &str) {
    *STATUS.lock().unwrap() = s.to_string();
}

/// For the Settings screen.
#[tauri::command]
pub fn presence_status() -> String {
    let s = STATUS.lock().unwrap().clone();
    if s.is_empty() { "Starting…".into() } else { s }
}

/// Is FL Studio running? (Windows: FL64.exe / FL.exe; checked without a console window.)
#[cfg(windows)]
fn fl_running() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // one tasklist call for both FL64.exe and FL.exe
    std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq FL*", "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| {
            let out = String::from_utf8_lossy(&o.stdout).to_lowercase();
            out.contains("\"fl64.exe\"") || out.contains("\"fl.exe\"")
        })
        .unwrap_or(false)
}
#[cfg(not(windows))]
fn fl_running() -> bool {
    false
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Called when the watcher logged a new version of a project.
pub fn saw_save(name: &str, n: u32) {
    let mut st = STATE.lock().unwrap();
    let t = now();
    st.current = match st.current.take() {
        // same project and still "in session": keep the start time
        Some((cur, _, since, last)) if cur == name && t.saturating_sub(last) < IDLE_SECS => Some((cur, n, since, t)),
        _ => Some((name.to_string(), n, t, t)),
    };
}

/// From the Settings switches.
#[tauri::command]
pub fn presence_config(enabled: bool, show_names: bool) {
    let mut st = STATE.lock().unwrap();
    st.enabled = enabled;
    st.show_names = show_names;
}

/// Start the background updater. `server` is the Crate server (for the Discord app id).
pub fn start(server: String) {
    std::thread::spawn(move || {
        crate::low_priority();
        let app_id = loop {
            match fetch_app_id(&server) {
                Some(id) => break id,
                None => {
                    set_status("Waiting for the Crate server to turn Discord on");
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
        };
        let mut fl_checked = 0u64;
        let mut fl = false;
        let mut client: Option<DiscordIpcClient> = None;
        let mut shown: Option<String> = None; // what Discord shows now (to only send changes)
        let mut sent_at = 0u64;
        loop {
            // Send it again every few minutes even without changes: if Discord was restarted
            // (or quietly dropped us) the status comes back on its own.
            if now().saturating_sub(sent_at) >= REFRESH_SECS {
                shown = None;
            }
            let want = {
                let mut st = STATE.lock().unwrap();
                if let Some((_, _, _, last)) = st.current {
                    if now().saturating_sub(last) > IDLE_SECS {
                        st.current = None;
                    }
                }
                if st.enabled { st.current.clone().map(|c| (c, st.show_names)) } else { None }
            };
            // FL open but nothing saved yet this session: still show "In FL Studio"
            if now().saturating_sub(fl_checked) >= 60 {
                fl = fl_running();
                fl_checked = now();
            }
            let enabled = STATE.lock().unwrap().enabled;
            let want = match want {
                Some(w) => Some(w),
                None if enabled && fl => Some(((String::new(), 0, fl_since(), 0), false)),
                None => None,
            };
            let key = want.as_ref().map(|((name, n, since, _), names)| format!("{name}|{n}|{since}|{names}"));
            if key != shown {
                // connect lazily; Discord may be closed, started later, or restarted
                if client.is_none() {
                    let mut c = DiscordIpcClient::new(&app_id);
                    if c.connect().is_ok() {
                        client = Some(c);
                    } else {
                        set_status("Discord isn't running on this PC (or blocks apps)");
                    }
                }
                if let Some(c) = client.as_mut() {
                    let ok = match &want {
                        Some(((name, n, since, _), names)) => {
                            let named = *names && !name.is_empty();
                            let details = if named { format!("Working on {name}") } else { "Making music".to_string() };
                            let state = if named { format!("v{n} · FL Studio") } else { "in FL Studio".to_string() };
                            let act = Activity::new()
                                .details(details.as_str())
                                .state(state.as_str())
                                .timestamps(Timestamps::new().start(*since as i64))
                                .assets(Assets::new().large_image("crate").large_text("Crate · projects & collab"))
                                .buttons(vec![Button::new("Crate Collab", SITE)]);
                            c.set_activity(act).map_err(|e| e.to_string())
                        }
                        None => c.clear_activity().map_err(|e| e.to_string()),
                    };
                    // Discord answers every command; read that answer, or a refusal stays invisible
                    // (the crate only writes) and unread answers pile up in the pipe.
                    let answer = ok.and_then(|_| c.recv().map(|(_, v)| v).map_err(|e| e.to_string()));
                    match answer {
                        Ok(v) if v["evt"] == "ERROR" => {
                            let msg = v["data"]["message"].as_str().unwrap_or("unknown error");
                            eprintln!("discord refused the status: {v}");
                            set_status(&format!("Discord refused the status: {msg}"));
                            shown = key; // don't hammer Discord with the same refused status
                            sent_at = now();
                        }
                        Ok(_) => {
                            set_status(if want.is_some() { "Showing in your Discord status ✓" } else { "Connected to Discord (nothing to show right now)" });
                            shown = key;
                            sent_at = now();
                        }
                        Err(e) => {
                            eprintln!("discord ipc: {e}");
                            set_status("Lost Discord, retrying…");
                            let _ = c.close();
                            client = None; // Discord went away; try again in 15 s
                            shown = None;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(15));
        }
    });
}

/// When FL was first seen open (for the "elapsed" timer).
fn fl_since() -> u64 {
    static SINCE: Mutex<u64> = Mutex::new(0);
    let mut s = SINCE.lock().unwrap();
    if *s == 0 || now().saturating_sub(*s) > 12 * 3600 {
        *s = now();
    }
    *s
}

fn fetch_app_id(server: &str) -> Option<String> {
    let url = format!("{}/collab/api/health", server.trim_end_matches('/'));
    tauri::async_runtime::block_on(async {
        let v: serde_json::Value = reqwest::Client::new().get(url).timeout(Duration::from_secs(10)).send().await.ok()?.json().await.ok()?;
        v["discord_app"].as_str().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())).map(String::from)
    })
}
