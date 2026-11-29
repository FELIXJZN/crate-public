# Security

Crate runs a server that people sign in to and upload files to, so security reports are taken seriously.

## Reporting a problem

Please **don't open a public issue** for a security problem. Use GitHub's private reporting instead: on this repository, go to **Security → Report a vulnerability**. Include what you found, how to reproduce it and what an attacker could do with it.

You'll get an answer as soon as possible. Once it's fixed and a release is out, you're welcome to be credited.

## Supported versions

Only the newest release gets security fixes. The desktop app updates itself, and server owners should pull the newest `crate-server` image.

## Running your own server

- Keep secrets (`CRATE_TOKEN`, `CRATE_SECRET`, `DISCORD_CLIENT_SECRET`, `GITHUB_TOKEN`) in `.env`, never in compose files or git.
- Put the server behind HTTPS (for example a Cloudflare tunnel or a reverse proxy).
- The collab folder must be writable only by the container user (uid 1000).
