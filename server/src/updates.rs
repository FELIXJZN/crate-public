//! App updates for the Crate desktop app.
//!
//! The repo is private, so the app can't download GitHub releases itself.
//! crate-server does it for the app: it reads the newest release of
//! GITHUB_REPO with GITHUB_TOKEN (fine-grained, "Contents: read" on that repo)
//! and serves
//!   /updates/latest.json             Tauri updater manifest, URLs rewritten to point here
//!   /updates/download/{id}/{name}    the installer, streamed from GitHub
//! The installers are signed in CI; the app checks the signature with its built-in
//! public key, so a tampered file is refused.
//!
//! Two channels:
//!   stable  the newest normal release (built from main)           — default
//!   demo    the newest release of any kind, test builds included (built from the demo branch)
//! The app picks one with the header `X-Crate-Channel: demo`, a browser with
//! `/updates/latest.json?channel=demo` or `/updates/demo/latest.json` / `/updates/demo/windows`.
//! A server can also default everyone to demo with CRATE_UPDATE_CHANNEL=demo (the home test server).

use axum::{
    body::Body,
    extract::{Path as UrlPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub struct Updates {
    repo: String,
    token: String,
    public_url: String,
    http: reqwest::Client,
    /// channel used when the app doesn't ask for one
    default_channel: Channel,
    /// per channel: (fetched at, manifest, asset ids of that release)
    cache: [Mutex<Option<(Instant, Value, Vec<u64>)>>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Channel {
    Stable = 0,
    Demo = 1,
}

impl Channel {
    pub fn parse(s: &str) -> Option<Channel> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stable" | "main" | "published" | "latest" => Some(Channel::Stable),
            "demo" | "test" | "beta" | "preview" => Some(Channel::Demo),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Demo => "demo",
        }
    }
}

fn log(msg: impl AsRef<str>) {
    println!("[crate-updates] {}", msg.as_ref());
}

impl Updates {
    pub fn from_env() -> Option<Arc<Updates>> {
        let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let token = env("GITHUB_TOKEN")?;
        let repo = env("GITHUB_REPO").unwrap_or_else(|| "your-github-name/crate".into());
        let public_url = env("CRATE_PUBLIC_URL").unwrap_or_else(|| "https://crate.example.com".into());
        let default_channel = env("CRATE_UPDATE_CHANNEL").and_then(|c| Channel::parse(&c)).unwrap_or(Channel::Stable);
        log(format!("app updates on: releases of {repo}, default channel {}", default_channel.name()));
        Some(Arc::new(Updates {
            repo,
            token,
            public_url: public_url.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .user_agent("crate-server")
                .timeout(Duration::from_secs(600))
                .build()
                .unwrap(),
            default_channel,
            cache: [Mutex::new(None), Mutex::new(None)],
        }))
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .bearer_auth(&self.token)
            .header("X-GitHub-Api-Version", "2022-11-28")
    }

    /// Which channel a request wants: header, then ?channel=, then the server default.
    fn channel(&self, headers: &HeaderMap, q: &ChannelQuery) -> Channel {
        headers
            .get("x-crate-channel")
            .and_then(|v| v.to_str().ok())
            .and_then(Channel::parse)
            .or_else(|| q.channel.as_deref().and_then(Channel::parse))
            .unwrap_or(self.default_channel)
    }

    async fn release(&self, ch: Channel) -> Result<Value, String> {
        let url = match ch {
            // "latest" on GitHub skips prereleases and drafts
            Channel::Stable => format!("https://api.github.com/repos/{}/releases/latest", self.repo),
            Channel::Demo => format!("https://api.github.com/repos/{}/releases?per_page=30", self.repo),
        };
        let v: Value = self
            .get(&url)
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| format!("GitHub: {e}"))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        match ch {
            Channel::Stable => Ok(v),
            // demo = newest published release of any kind, so a stable release that is
            // newer than the last test build reaches demo users too
            Channel::Demo => newest_release(v.as_array().map(|a| a.as_slice()).unwrap_or_default())
                .cloned()
                .ok_or_else(|| "no releases yet".to_string()),
        }
    }

    /// The channel's newest release's latest.json with download URLs pointing at this server.
    async fn manifest(&self, ch: Channel) -> Result<(Value, Vec<u64>), String> {
        let mut cache = self.cache[ch as usize].lock().await;
        if let Some((at, m, ids)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(300) {
                return Ok((m.clone(), ids.clone()));
            }
        }
        let rel = self.release(ch).await?;
        let assets = rel["assets"].as_array().cloned().unwrap_or_default();
        let ids: Vec<u64> = assets.iter().filter_map(|a| a["id"].as_u64()).collect();
        let manifest_asset = assets
            .iter()
            .find(|a| a["name"] == "latest.json")
            .ok_or("the newest release has no latest.json (was it built with the signing key?)")?;
        let mut m: Value = self
            .get(manifest_asset["url"].as_str().unwrap_or_default())
            .header(header::ACCEPT, "application/octet-stream")
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| format!("GitHub: {e}"))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        // Rewrite each platform's URL (github.com/.../download/vX/File.exe) to /updates/download/<id>/<File.exe>
        if let Some(platforms) = m["platforms"].as_object_mut() {
            for p in platforms.values_mut() {
                let file = p["url"].as_str().and_then(|u| u.rsplit('/').next()).unwrap_or_default().to_string();
                let file = percent_decode(&file);
                if let Some(a) = assets.iter().find(|a| a["name"].as_str() == Some(file.as_str())) {
                    p["url"] = json!(format!(
                        "{}/updates/download/{}/{}",
                        self.public_url,
                        a["id"].as_u64().unwrap_or(0),
                        percent_encode(&file)
                    ));
                }
            }
        }
        *cache = Some((Instant::now(), m.clone(), ids.clone()));
        Ok((m, ids))
    }
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Newest non-draft release that has a latest.json, by publish time.
fn newest_release(list: &[Value]) -> Option<&Value> {
    list.iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter(|r| r["assets"].as_array().map(|a| a.iter().any(|x| x["name"] == "latest.json")).unwrap_or(false))
        .max_by(|a, b| a["published_at"].as_str().unwrap_or("").cmp(b["published_at"].as_str().unwrap_or("")))
}

#[derive(serde::Deserialize, Default)]
pub struct ChannelQuery {
    channel: Option<String>,
}

async fn latest(State(u): State<Arc<Updates>>, headers: HeaderMap, Query(q): Query<ChannelQuery>) -> Response {
    let ch = u.channel(&headers, &q);
    latest_for(&u, ch).await
}

async fn latest_demo(State(u): State<Arc<Updates>>) -> Response {
    latest_for(&u, Channel::Demo).await
}

async fn latest_for(u: &Updates, ch: Channel) -> Response {
    match u.manifest(ch).await {
        Ok((m, _)) => ([(header::CACHE_CONTROL, "no-cache")], Json(m)).into_response(),
        Err(e) => {
            log(format!("no update manifest: {e}"));
            // 204 = "no update" for the Tauri updater, so the app just carries on
            StatusCode::NO_CONTENT.into_response()
        }
    }
}

async fn download(State(u): State<Arc<Updates>>, UrlPath((id, name)): UrlPath<(u64, String)>) -> Response {
    // only assets of a channel's newest release
    let mut ok = false;
    for ch in [Channel::Stable, Channel::Demo] {
        if let Ok((_, ids)) = u.manifest(ch).await {
            if ids.contains(&id) {
                ok = true;
                break;
            }
        }
    }
    if !ok {
        return (StatusCode::NOT_FOUND, "not part of the newest release").into_response();
    }
    let res = u
        .get(&format!("https://api.github.com/repos/{}/releases/assets/{id}", u.repo))
        .header(header::ACCEPT, "application/octet-stream")
        .send()
        .await;
    let res = match res.and_then(|r| r.error_for_status()) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("GitHub: {e}")).into_response(),
    };
    let len = res.content_length();
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let mut b = Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{plain}\""));
    if let Some(l) = len {
        b = b.header(header::CONTENT_LENGTH, l);
    }
    b.body(Body::from_stream(res.bytes_stream())).unwrap()
}

/// Fixed link for people you invite: always the newest Windows installer.
/// /updates/windows → 302 to /updates/download/<id>/Crate_x.y.z_x64-setup.exe
async fn windows(State(u): State<Arc<Updates>>, headers: HeaderMap, Query(q): Query<ChannelQuery>) -> Response {
    let ch = u.channel(&headers, &q);
    windows_for(&u, ch).await
}

async fn windows_demo(State(u): State<Arc<Updates>>) -> Response {
    windows_for(&u, Channel::Demo).await
}

async fn windows_for(u: &Updates, ch: Channel) -> Response {
    match u.manifest(ch).await {
        Ok((m, _)) => {
            let url = m["platforms"]["windows-x86_64-nsis"]["url"]
                .as_str()
                .or_else(|| m["platforms"]["windows-x86_64"]["url"].as_str())
                .unwrap_or_default()
                .to_string();
            if url.is_empty() {
                return (StatusCode::NOT_FOUND, "no Windows installer in the newest release").into_response();
            }
            Response::builder()
                .status(StatusCode::FOUND)
                .header(header::LOCATION, url)
                .header(header::CACHE_CONTROL, "no-cache")
                .body(Body::empty())
                .unwrap()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("no release available: {e}")).into_response(),
    }
}

/// What this server hands out by default, for the app's Settings → Updates.
async fn channel_info(State(u): State<Arc<Updates>>) -> Response {
    Json(json!({ "default": u.default_channel.name(), "channels": ["stable", "demo"] })).into_response()
}

pub fn router(u: Arc<Updates>) -> Router {
    Router::new()
        .route("/windows", get(windows))
        .route("/latest.json", get(latest))
        .route("/demo/windows", get(windows_demo))
        .route("/demo/latest.json", get(latest_demo))
        .route("/channel", get(channel_info))
        .route("/download/{id}/{name}", get(download))
        .with_state(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percent() {
        assert_eq!(percent_encode("Crate_0.4.0_x64-setup.exe"), "Crate_0.4.0_x64-setup.exe");
        assert_eq!(percent_encode("a b.exe"), "a%20b.exe");
        assert_eq!(percent_decode("a%20b.exe"), "a b.exe");
        assert_eq!(percent_decode("bad%2"), "bad%2");
    }

    #[test]
    fn channels() {
        assert_eq!(Channel::parse("Demo"), Some(Channel::Demo));
        assert_eq!(Channel::parse("stable"), Some(Channel::Stable));
        assert_eq!(Channel::parse("x"), None);
        let j = |tag: &str, at: &str, draft: bool, manifest: bool| {
            json!({"tag_name": tag, "published_at": at, "draft": draft,
                   "assets": if manifest { json!([{"name": "latest.json"}]) } else { json!([]) }})
        };
        let list = vec![
            j("v0.7.8-demo.2", "2026-11-26T10:00:00Z", true, true),   // draft: skip
            j("v0.7.8-demo.1", "2026-11-25T10:00:00Z", false, true),
            j("v0.7.7", "2026-11-24T10:00:00Z", false, true),
            j("v0.7.9-demo.1", "2026-11-27T10:00:00Z", false, false), // no manifest: skip
        ];
        assert_eq!(newest_release(&list).unwrap()["tag_name"], "v0.7.8-demo.1");
    }
}
