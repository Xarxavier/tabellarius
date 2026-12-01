# Self-hosting the Tabellarius website

Generic templates for running the website (landing page, download page, sign-in) on a Linux server with systemd, nginx and PostgreSQL. Copy them to the server and replace every placeholder (`tabellarius.example.com`, `sso.example.com`, passwords, ports). Real values never go into this repository.

| File | Installed as |
|---|---|
| `tabellarius.service.example` | `/etc/systemd/system/tabellarius.service` |
| `env.example` | `/etc/tabellarius/env` (root, mode 600) |
| `nginx-site.conf.example` | `/etc/nginx/sites-available/<your domain>` |
| `deploy.sh.example` | `/opt/tabellarius/deploy.sh` (root) |
| `../azure-pipelines.yml` | Example CI for Azure Pipelines (any CI works: build `FRONT`, copy `dist/web/browser` into `wwwroot`, test, build the release binary) |

## One-time setup

1. Install PostgreSQL, nginx and certbot. The binary is self-contained (no runtime to install).
2. Database: `sudo -u postgres psql -c "create user tabellarius with password '...';" -c "create database tabellarius owner tabellarius;"`.
3. System user and folders: `useradd --system --home /opt/tabellarius tabellarius`, `mkdir -p /opt/tabellarius/{app,releases} /etc/tabellarius`.
4. Register a confidential client at your OpenID Connect provider: redirect URI `https://<your domain>/auth/callback`, post-logout redirect URI `https://<your domain>/`, scopes `openid profile email`, PKCE S256. Put its values in `/etc/tabellarius/env`.
5. Install the unit, `systemctl daemon-reload`.
6. nginx site + `certbot --nginx -d <your domain>`. The example rate-limits `/api/telemetry/` and `/auth/`, sends HSTS, and logs client addresses truncated (`/24`, `/48`): nginx's default access log keeps full client IPs, which the statistics disclosure promises not to store. Behind a CDN, set `real_ip_header`/`set_real_ip_from` first.
7. Deploy: the CI artifact `web` contains `tabellarius-web` (the server binary, Linux x86_64) and `wwwroot/` (the built website). Copy it to `/opt/tabellarius/releases/<n>` and run `/opt/tabellarius/deploy.sh /opt/tabellarius/releases/<n>`.

The binary is built in a pinned Debian 12 image and needs glibc 2.36 or newer. Only the core variables of `env.example` are required; every newer setting is optional with a production default. The app migrates its schema at startup and exposes `/health/live` (process up) and `/health` (database reachable).

## Publishing the Windows installer

The download page reads `wwwroot/downloads/desktop.json`:

```json
{
  "version": "0.1.0",
  "fileName": "Tabellarius_0.1.0_x64-setup.exe",
  "url": "/downloads/Tabellarius_0.1.0_x64-setup.exe",
  "sha256": "<hex>",
  "publishedAt": "2026-01-15T09:00:00Z"
}
```

Copy the installer and this manifest into `/opt/tabellarius/app/wwwroot/downloads/` (or let the release do it). Without the manifest the page says the first build is not published yet. `url` must be a same-origin path or an `https` link.
