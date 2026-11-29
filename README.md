# ▣ Crate — version history and collabs for FL Studio projects

Splice Studio used to keep every version of your projects and let you share them with collaborators. It shut down in 2023. **Crate brings that back, made for FL Studio**, and you can host it yourself.

> **Developers who make music: we're looking for you.** Crate is open source (AGPL-3.0), written in **Rust** (Tauri 2 + axum) with plain **HTML/CSS/JS** screens, no framework. Small codebase, real users, lots of room to shape it. Jump to [Start here](#start-here) or say hi on X: [@CrateEverytkn](https://x.com/CrateEverytkn).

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

## Start here

**Tech stack**

| Where | What |
|---|---|
| Desktop app | Tauri 2 (Rust) + plain HTML/CSS/JS in `src/` |
| Server | Rust, axum, tokio; one JSON file + content-addressed files on disk |
| FL Studio reading | `core/`: our own `.flp` reader (BPM, plugins, channels, samples) |
| Website | `src/collab/`: plain JS, served by the server |
| Tests / CI | `cargo test`, GitHub Actions (Windows installer, Linux, Docker image) |

**Your first 15 minutes**

1. Skim the "Parts" table above: three parts, one repo.
2. Run the tests: `cargo test -p crate-core -p crate-server`. No FL Studio needed.
3. Run the server locally (`cargo run -p crate-server`) and open the Collab site, or the app with `npx tauri dev`.
4. Pick an issue labelled [**good first issue**](https://github.com/FELIXJZN/crate-public/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22). Comment on it so nobody does the same work twice.
5. Open a pull request. Small and focused beats big and perfect.

**Bigger things we'd love help with:** a macOS build, sample-accurate stem playback (native audio engine), splitting the big files into modules. See issues labelled [**help wanted**](https://github.com/FELIXJZN/crate-public/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22).

**Not a coder?** Bug reports, testing with other FL versions and other DAWs, and ideas from your own workflow help just as much. Read [CONTRIBUTING.md](CONTRIBUTING.md). Found a security problem? Read [SECURITY.md](SECURITY.md) first instead of opening a public issue.

**Talk to us:** open an issue, or DM [@CrateEverytkn](https://x.com/CrateEverytkn) on X.

## Roadmap ideas

Sample-accurate stem playback (native audio engine), comments on the exact second, A/B between versions, client approvals, a VST that sends a bounce to Crate, iPhone/iPad app.

## Licence

Crate is free software under the **GNU Affero General Public License v3.0** ([LICENSE](LICENSE)): use it, change it, share it. If you run a changed version as a service for others, you have to share your changes under the same licence.
