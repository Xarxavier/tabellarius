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

## Publishing the Windows app

The CI's Windows job (`scripts/package-desktop.ps1`) puts the desktop build into the `web` artifact's `wwwroot/downloads/`, so deploying the website also publishes the app. By hand: run that script on Windows and copy its output into `/opt/tabellarius/app/wwwroot/downloads/`:

```json
{
  "version": "0.4.4",
  "file": "tabellarius-0.4.4-win-x64.zip",
  "sha256": "<hex>",
  "size": 4903138,
  "date": "2026-01-15T09:00:00Z"
}
```

`desktop.json` is read by the download page and by `/install.ps1` (served by the app, so nginx must pass `/install.ps1` to it, as the example's catch-all `location /` does), which downloads `/downloads/<file>` and checks its size and SHA-256. Signed builds also publish `desktop.json.sig` (the app's update check refuses the manifest without it when the build has a public key compiled in); deploy it with the rest of `wwwroot/downloads/`. Without the manifest the page says no build is published yet and the installer explains it. Set `PUBLIC_BASE_URL` (or `OIDC_REDIRECT_URI`) so the installer is rendered with the public `https` URL.

### Update signing keys

Signed builds need three pipeline variables, kept **in the same variable group** (or the same pipeline) so a release can never pick up one without the others:

| Variable | Kind | Value |
|---|---|---|
| `TABELLARIUS_UPDATE_SIGNING_KEY` | secret (lock icon) | base64 of the 32-byte Ed25519 seed, from `scripts/new-update-key.ps1`; never in a file or the repository |
| `TABELLARIUS_UPDATE_PUBLIC_KEY` | plain | the matching public key; up to 4 comma-separated during a rotation |
| `TABELLARIUS_REQUIRE_SIGNED` | plain | `1` on the release pipeline: the CI guard (`tabellarius-sign check`) then fails whenever the public key is missing, instead of building a copy that accepts unsigned manifests |

The guard also fails when the public key is set without a matching signing key, and refuses any `TABELLARIUS_REQUIRE_SIGNED` value other than `1`, `true`, `0` or `false`. Rotation (old and new key listed together for one release, then signing with the new one) is described in docs/ARCHITECTURE.md, "Desktop updates". The manifest carries no expiry: someone who controls the server can serve an older signed manifest again, which at worst keeps installs on that older version (it cannot install anything unsigned, and the app never moves to an older version than it runs).
