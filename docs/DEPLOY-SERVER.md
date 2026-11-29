# Running your own Crate server

`crate-server` is one Docker container. It:

- reads your **FL project folders** (read-only, usually over SMB) and keeps a version of every `.flp` save,
- hosts **Crate Collab** at `/collab/` (web app + API for the desktop app),
- hands out **app updates** at `/updates/` from your GitHub releases.

```
project folders ──SMB, read-only──▶ crate-server :7878 ──▶ your reverse proxy / tunnel (HTTPS)
                                         │
                                         └─ /collab data (projects, bounces, stems, covers) on a big disk
```

## 1. What you need

- A Linux machine with Docker (a home server, NAS or a small VPS).
- The SMB share with your projects: host IP, share name, user and password (or run Crate on the machine that has the folder and bind-mount it).
- For Collab: a domain behind HTTPS and a **Cloudflare Access** application (free tier) for Google sign-in. Without `CF_TEAM` / `CF_AUD`, Collab stays off and only the version history runs.

## 2. Start it

```bash
mkdir crate && cd crate
curl -O https://raw.githubusercontent.com/<owner>/<repo>/main/deploy/docker-compose.yml
curl -o .env https://raw.githubusercontent.com/<owner>/<repo>/main/deploy/.env.example
nano .env            # fill in at least SMB_*, CRATE_TOKEN, CRATE_PUBLIC_URL
docker compose up -d
docker logs -f crate
```

Prefer building it yourself? Clone the repo, change `image:` to `build: .` in the compose file and run `docker compose up -d --build`.

The log shows which project folders it reads and whether Collab is on.

## 3. Collab sign-in (Cloudflare Access)

1. Cloudflare Zero Trust → **Access → Applications → Add → Self-hosted**.
2. Domain: your Crate host, path `collab/login` (and `auth/` if you use Discord sign-in). Identity provider: Google.
3. Policy: allow everyone with a Google account (Crate decides who gets in, see below), or only certain emails.
4. Copy the **Application Audience (AUD) tag** into `CF_AUD`, and your team name (`<team>.cloudflareaccess.com`) into `CF_TEAM`.
5. Route only `/collab`, `/auth` and `/updates` to `http://<docker-host>:7878` from your tunnel or reverse proxy. The rest of the server (`/api`, the dashboard) is for your own network.

**Who gets in:** emails in `CRATE_OWNERS` (admins) and `CRATE_COLLAB_ALLOW` always; everyone else lands on the admin panel's waiting list, where you allow or block them. Optional: `UPLINK_API_URL` + `UPLINK_TOKEN` point at an outside user directory that answers who's allowed.

## 4. Settings worth knowing

| Setting | What it does |
|---|---|
| `COLLAB_PATH` | Host folder for Collab data. Put it on a big disk; it holds every shared version, bounce and stem. Must be writable for uid 1000. |
| `CRATE_COLLAB_MIN_DISK_GB` | Collab stays off if that folder has less free space (protects you when a disk didn't mount). `0` = no check. |
| `CRATE_TRANSFER_MBPS` | Speed limit for big transfers, so one upload doesn't make the site unusable. Keep it under your upload speed. |
| `CRATE_QUOTA_GB` | Storage per person; can also be set per person in the admin panel. |
| `CRATE_KOFI` | Your Ko-fi page name: shows a tip button on the site and in the app. |
| `CRATE_SITE_NAMES` | Words the public start page cycles through ("Make music together with …"). |
| `DISCORD_CLIENT_ID` / `_SECRET` | Sign in with Discord and Rich Presence. Redirect URL: `https://<your host>/auth/discord/callback`. |

Everything is listed in [deploy/.env.example](../deploy/.env.example).

## 5. App updates

The desktop app asks `https://<your host>/updates/latest.json`. crate-server reads the newest release of `GITHUB_REPO` and serves it.

1. Make an updater key pair: `npx tauri signer generate -w crate.key`.
2. In your GitHub repo: secrets `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) and the variable `TAURI_UPDATER_PUBKEY` with the public key. CI builds signed installers on every version bump.
3. Point the app at your server before building (it defaults to the official crate.evrytkn.com): `plugins.updater.endpoints` in `src-tauri/tauri.conf.json`, the default server in `src-tauri/src/collab.rs` and `SITE` in `src-tauri/src/presence.rs`.
4. Private repo? Give crate-server a fine-grained token with *Contents: read-only* on that repo (`GITHUB_TOKEN`).

Test builds: pushes to a `demo` branch with a version like `0.8.0-demo.1` become prereleases; apps (or a server with `CRATE_UPDATE_CHANNEL=demo`) can follow that channel.

## 6. Updating the server

```bash
docker compose pull && docker compose up -d
```

Versions live in the `crate-data` volume and Collab data in `COLLAB_PATH`, so updates keep everything.

## Troubleshooting

| Problem | Check |
|---|---|
| No projects found | `docker exec crate ls /projects`: empty means the SMB mount failed. Check `SMB_*`, and use an IP for `SMB_HOST`. |
| Collab says "can't write to /collab" | The host folder must be writable for uid 1000: `chown -R 1000:1000 <COLLAB_PATH>`. On a CIFS mount use `uid=1000,gid=1000,forceuid,forcegid`. |
| Collab is off | `CF_TEAM` / `CF_AUD` missing, or less free space than `CRATE_COLLAB_MIN_DISK_GB`. The log says which. |
| `/api` answers 401 | `CRATE_TOKEN` in the app and on the server don't match. |
