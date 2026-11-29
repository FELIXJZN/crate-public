# ▣ Crate — version history and collabs for FL Studio projects

Splice Studio used to keep every version of your projects and let you share them with collaborators. It shut down in 2023. **Crate brings that back, made for FL Studio**, and you can host it yourself.

- **Every save is a version.** Crate watches your project folders; every Ctrl+S in FL keeps a copy. Timeline per project, ★ star the good ones, notes, "open as copy", "make current".
- **It reads your .flp.** Per version: BPM, plugins, channels and samples, and what changed since the last one (`+ Vital`, `− 3 samples`, `BPM 150 → 155`).
- **Renders and stems.** Keep a render with a version and play it in the app. Stems exported with FL's "Split mixer tracks" are found next to the project, play together as a stack (mute / solo / volume per stem) and can upload to Collab automatically.
- **Crate Collab** (web + app): share a project, send versions, see who changed what, listen to bounces with a scrubbable waveform, public read-only links (e.g. for teachers).
- **Stem requests** for plugins you don't own: tick the channels you can't open and ask for stems, or a full stem set for another DAW.
- **Library and release info:** cover art, status (in progress → mixing → mastered → released), release date, label, ISRC/UPC, store links, music video, credits.
- **Samples & licenses checklist**, **Discord** sign-in, webhooks and Rich Presence, an **admin panel** with roles and badges, and an optional **Ko-fi** tip button.

## Parts

| Part | What it is |
|---|---|
| **Crate desktop app** (`src-tauri/`, `src/`) | Windows (and Linux) app: version history, renders and stems, Collab, Discord status. Tauri 2 + Rust, updates itself. |
| **crate-server** (`server/`) | Rust (axum) server in Docker: hosts Crate Collab (`src/collab/`), keeps versions of projects on a share, serves app updates. |
| **crate-core** (`core/`) | Shared logic: the FLP reader, the version store, finding renders and stems. |

## Run it

- **Server:** [docs/DEPLOY-SERVER.md](docs/DEPLOY-SERVER.md) — Docker Compose, every setting is in [deploy/.env.example](deploy/.env.example).
- **Official server:** **https://crate.evrytkn.com** — the app connects there by default.
- **App:** build it (below). Running your own server? Change `crate.evrytkn.com` to your address in `src-tauri/tauri.conf.json` (`plugins.updater.endpoints`), `src-tauri/src/collab.rs` (default server) and `src-tauri/src/presence.rs` (`SITE`) before building your installers.

## Build it yourself

```bash
# desktop app (needs Rust, Node 22 and the Tauri prerequisites for your OS)
npm install
npx tauri dev

# server
cargo run -p crate-server        # see server/src/main.rs for the CRATE_* settings

# tests
cargo test -p crate-core -p crate-server
```

Signed app updates need your own key pair: see "App updates" in [docs/DEPLOY-SERVER.md](docs/DEPLOY-SERVER.md).

## Helping out

Help is very welcome: bug reports, ideas, code, testing with other FL versions and other DAWs. Start with [CONTRIBUTING.md](CONTRIBUTING.md). Found a security problem? Read [SECURITY.md](SECURITY.md) first instead of opening a public issue.

Roadmap ideas: sample-accurate stem playback (native audio engine), comments on the exact second, A/B between versions, client approvals, a VST that sends a bounce to Crate, iPhone/iPad app.

## Licence

Crate is free software under the **GNU Affero General Public License v3.0** ([LICENSE](LICENSE)): use it, change it, share it. If you run a changed version as a service for others, you have to share your changes under the same licence.
