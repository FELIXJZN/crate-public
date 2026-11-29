# Crate prototype reliability and demo plan

## Goal

Prepare `crate-public` as a safer, usable prototype for showing to potential teammates and testing on Windows 10 and Windows 11 PCs, especially lower-powered computers.

## Repository improvements to implement

### 1. Windows 10/11 low-end performance

- Enable low-power mode automatically on PCs with four CPU threads or fewer.
- Remove blur, shadows, animations, and Christmas snow effects in low-power mode.
- Use a simple, responsive layout on narrow and low-resolution screens.
- Respect `prefers-reduced-motion` when Windows or WebView2 exposes it.
- Avoid full timeline redraws when a background project scan finds no changes.
- Keep project scanning, compression, indexing, and maintenance off the UI-critical path.
- Add bounded retries for file captures so a save that is still being written does not block the app.
- Add a visible progress state for scanning and moving history.

### 2. Safer prototype behavior

- Warn before replacing the current project file with an older version.
- Keep the current file as another version before restoring it.
- Make storage moves copy-only until every file is verified.
- Avoid deleting history after an interrupted or incomplete move.
- Keep starred versions during automatic pruning.
- Preserve a basic backup/recovery path for `index.json`.
- Check for disk space before captures, compression, moves, or Collab uploads.
- Improve error messages for offline folders, locked project files, missing disks, and interrupted writes.

### 3. Audio and stem reliability

- Analyze only one waveform at a time.
- Avoid decoding very large audio files in JavaScript memory.
- Keep the existing Rust WAV peak reader for fast, lightweight waveform scanning.
- Rate-limit stem loading and cache derived waveform data.
- Keep the stem stack closed until the user opens it.
- Prefer native or streamed playback for large files instead of reading every file fully into memory.
- Show clear loading, buffering, and failed-file states.

### 4. Maintainability

- Split large frontend modules such as `src/projects.js` and `src/collab/collab.js` into focused modules over time.
- Split large Rust modules such as `server/src/collab.rs` when they become a change-risk area.
- Remove the licensing mismatch: the workspace currently declares `UNLICENSED` while the repository is AGPL-3.0.
- Keep package, Tauri, and Rust version values synchronized.
- Add an architecture overview for contributors.
- Add setup smoke-test instructions for Windows, Linux, and Docker.

### 5. Tests

- Continue Rust tests for the core and server.
- Add tests for:
  - project capture and duplicate detection;
  - starred-version retention;
  - restore-before-capture behavior;
  - interrupted storage moves;
  - missing, locked, or oversized files;
  - WAV parsing, including 16-, 24-, and 32-bit files;
  - corrupted or missing history copies;
  - disk-full and offline-folder scenarios.
- Add manual frontend smoke tests for:
  - selecting and searching projects;
  - opening and restoring versions;
  - stem playback and mute/solo controls;
  - settings, low-power mode, and tray startup;
  - Windows 10 and 11 at 1280×720 and 900×560 minimum window sizes.

## Demo build

Create a Windows NSIS demo installer with:

- a prominent `DEMO` badge in the app header;
- `Crate — DEMO` as the window title;
- a `0.7.14-demo.<run-number>` style version;
- a workflow artifact, rather than a stable GitHub Release;
- 30-day artifact retention;
- no replacement of stable release files;
- no signed updater requirement for the prototype.

## Demo workflow

1. Build with the Windows GitHub Actions runner.
2. Run Rust core tests.
3. Build Tauri with the NSIS bundle.
4. Upload `*.exe` from `target/release/bundle/nsis/` as a workflow artifact.
5. Download the installer from the completed workflow run.
6. Test it on a clean Windows 10 PC and a clean Windows 11 PC.

## Prototype testing checklist

Before showing the prototype to teammates:

- Back up a test FL Studio project folder.
- Verify normal save detection.
- Verify one save does not create duplicate versions.
- Verify `Make current` recovers the old project safely.
- Verify `Open as copy` works while FL Studio is running.
- Verify low-power mode noticeably reduces effects and redraw work.
- Verify the app works at 1280×720 and 900×560.
- Verify the app remains usable with 4 GB of RAM.
- Verify tray startup, close-to-tray, and manual rescan.
- Verify the demo badge is visible and clearly distinguishes the build.
- Record known limitations and do not present the prototype as production-ready.

## Team handoff

The first helpful teammate roles are:

1. A producer/beta tester for real FL Studio workflows.
2. A Rust contributor for file watching and storage reliability.
3. A frontend/accessibility contributor for responsive, low-cost UI behavior.
4. A Windows tester for Win10/Win11, WebView2, and installer edge cases.

Keep the first issues small and reproducible:

- one restore scenario;
- one low-end performance case;
- one installer/UI label change;
- one missing-disk or locked-file case;
- one accessibility or keyboard-navigation improvement.

## Status

This branch is intended for a prototype. The recommendations above were not all implemented, and a demo `.exe` was not produced in this session because repository write access was unavailable.
