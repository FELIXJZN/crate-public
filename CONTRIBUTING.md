# Contributing to Crate

Thanks for wanting to help! Crate is a small project made by a producer for producers, so every bug report, idea and pull request counts.

## Ways to help

- **Report a bug:** open an issue with what you did, what you expected and what happened. Mention your Windows and FL Studio version. An `.flp` that shows the problem helps a lot (only share files you're allowed to share).
- **Suggest a feature:** open an issue and describe the problem you want solved, not just the solution.
- **Test:** other FL versions, other DAWs (Ableton, REAPER, Bitwig…), big projects, network drives.
- **Code:** pick an issue (look for `good first issue`) or open one first for bigger changes, so we can agree on the approach before you spend time on it.

## Code

- Rust: `cargo fmt` and `cargo clippy` before you push; keep `cargo test -p crate-core -p crate-server` green.
- The app's screens are plain HTML/CSS/JS in `src/` (no framework); the collab site is in `src/collab/`.
- Keep changes focused: one fix or feature per pull request.
- Write UI text and docs in plain English.
- Never commit secrets, tokens or personal data (emails, IPs, Cloudflare IDs). Settings go in `.env`, never in code.

## Licence of contributions

By sending a pull request you agree that your contribution is licensed under the project's licence, the GNU AGPL v3.0.

## Be kind

Be respectful to everyone. Harassment or abuse gets you removed from the project.
