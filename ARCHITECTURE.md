# How Crate is put together

A map for new contributors: what lives where, how data flows, and where to start for common changes.

## The three parts

```
┌──────────────────────────┐        ┌──────────────────────────────┐
│ Crate desktop app        │  HTTPS │ crate-server (Docker)        │
│ src-tauri/ (Rust)        │◀──────▶│ server/ (Rust, axum)         │
│ src/ (HTML/CSS/JS)       │        │  /collab  Crate Collab API   │
│                          │        │  /updates app updates        │
│ watches project folders  │        │  /api     project history    │
│ keeps versions locally   │        └──────────────┬───────────────┘
└────────────┬─────────────┘                       │ serves
             │ uses                                ▼
             ▼                        src/collab/ (the website)
      core/ (Rust library)
      FLP reader · version store · renders & stems finder
```

| Folder | What | Start reading at |
|---|---|---|
| `core/` | Shared logic, no UI: reading `.flp` files (`flp.rs`), the version store with dedup + zstd, finding renders/stems next to a project (`projects.rs`). | `ProjectStore::capture`, `find_media` |
| `src-tauri/` | The desktop app's Rust side: folder watcher, Tauri commands the screens call, Collab client, Discord presence, audio cache, log file. | `lib.rs` (`generate_handler!` lists every command) |
| `src/` | The desktop app's screens: plain HTML/CSS/JS, no framework, no build step. | `projects.js` (project list + timeline), `media.js` (renders, stems, release, player) |
| `src/collab/` | Crate Collab website, also served by the server. `stemstack.js` is shared with the app. | `collab.js` (`route()` picks the page) |
| `server/` | crate-server: Collab API, sign-in (Cloudflare Access + Discord), uploads, play links, release tags, app updates. | `collab.rs` (`router()` at the bottom lists every route) |
| `deploy/`, `docs/` | Docker Compose + `.env.example`, the deploy guide. | `docs/DEPLOY-SERVER.md` |

## Data flow

1. **A save in FL** → the watcher (`src-tauri/src/projects.rs`) sees the `.flp` change → `ProjectStore::capture` hashes it; if it's new, the file is stored compressed (`blobs/<hash>.zst`) and a version is added to `index.json` (previous good copy: `index.json.bak`).
2. **Sharing** → the app uploads the version to crate-server (`collab_push_version`), large files in chunks (`upload_file`), paced so one upload doesn't fill the line.
3. **Collab data** on the server lives in `CRATE_COLLAB_DIR`: `collab.json` (projects, people, requests, release info) and `blobs/<sha256>` (every file once, by hash).
4. **Playing** → the browser/app asks for a signed play link (`POST /projects/{id}/play`), then streams `/collab/api/play/<hash>` with Range support. Links are stable per day and files are immutable, so browsers cache them; the app also keeps them in its own disk cache (`src-tauri/src/cache.rs`).

## Conventions

- **No secrets in code.** Settings come from env vars (`server/src/main.rs`, `deploy/.env.example`).
- **Files are content-addressed** (sha256): never overwrite a blob, add a new one.
- **The server never trusts the client**: every route checks the sign-in and project membership; play links are HMAC-signed.
- **UI text** is plain English, short, and says what happens.
- **Tests**: `cargo test -p crate-core -p crate-server` must stay green. Put a test next to the code you change (`#[cfg(test)] mod …`).

## Common changes

| I want to… | Look at |
|---|---|
| read something new from `.flp` files | `core/src/flp.rs` + a test with a small fake FLP (see `fake_flp` in the tests) |
| add a button to a project in the app | `src/projects.js` → `renderDetail` / `versionDetail` |
| add an API route | `server/src/collab.rs` → handler + `router()`; call it from `collab.js` (`api()`) and the app (`cc()` in `projects.js`) |
| add a Tauri command | write it in `src-tauri/src/*.rs`, register it in `lib.rs`, call it with `inv("name", {…})` |
| change a theme | `src/styles.css` / `src/collab/collab.css` (CSS variables at the top) |
