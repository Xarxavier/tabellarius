# Tabellarius

Free, open-source desktop mail client for Windows that handles your mailboxes **safely**: IMAP/SMTP and Microsoft accounts, phishing and hidden-content detection, account passwords and sign-in tokens kept in the Windows Credential Manager (never in Tabellarius files), mail and account settings cached on this PC encrypted and tied to your Windows account, an optional app lock, and sanitized mail for Maiordomus, the open-source personal assistant.

> Status: early development. The website (landing page, download page, sign-in) and the desktop mail client (IMAP/SMTP and Microsoft accounts, local cache, security pipeline) work; see docs/ARCHITECTURE.md for what is still planned.

The name: in a Roman household the *tabellarius* was the slave who carried the letters — a sibling of the *maiordomus* who ran the house.

## How it is built

- **Website** (`apps/web`) — a Rust (axum + tokio) host serving the Angular site (`FRONT/projects/web`) from the same origin, sign-in through the platform's OpenID Connect provider (no passwords stored here), `/api/**` and health endpoints. PostgreSQL in production, in-memory for local development.
- **Desktop app** (`apps/desktop`) — a Tauri 2 app with an Angular UI (`FRONT/projects/desktop`), distributed as a Windows installer. It connects to your own IMAP/SMTP and Microsoft (Outlook.com, Hotmail, Microsoft 365) accounts through the mail engine (`crates/tabellarius-mail`); every message goes through the security pipeline (`crates/tabellarius-mail-security`) before it is shown, as text only.
- **Shared core** (`crates/`) — hexagonal: `tabellarius-application` holds entities, ports and use cases; adapters live in `tabellarius-infrastructure-*` crates; the apps are composition roots.

Contracts: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Self-hosting: [infra/README.md](infra/README.md).

## Development

Requirements: Rust via rustup (the toolchain is pinned in `rust-toolchain.toml`; `rustup toolchain install` fetches it), a C compiler (MSVC build tools on Windows, `build-essential` on Linux), a native Perl and `make` to build the vendored OpenSSL behind the encrypted mail store (Linux: `perl`, `make`; Windows: [Strawberry Perl](https://strawberryperl.com/), on `PATH` or named by the `PERL` environment variable; Git for Windows' bundled Perl does not work), Node.js 24.15+ or 26+ (Angular 22), PostgreSQL (optional for local runs). For the desktop app on Windows: the Microsoft C++ build tools and WebView2 (preinstalled on Windows 10/11).

```sh
# Rust: format, lint, test (server side; the desktop app is built separately)
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test

# Frontend: test and build both apps
cd FRONT && npm ci && npm test && npm run build
```

### Run the website locally (no real provider needed)

```sh
# 1. A local mock OpenID Connect issuer (development only, signs you in as a fake user)
cargo run -p tabellarius-mock-oidc            # http://127.0.0.1:5201

# 2. The website host, in memory, pointed at the mock issuer and the built frontend
APP_ENVIRONMENT=Development DB_PROVIDER=InMemory WEB_ROOT=FRONT/dist/web/browser \
OIDC_ISSUER=http://127.0.0.1:5201 OIDC_CLIENT_ID=tabellarius-dev OIDC_CLIENT_SECRET=dev-secret \
cargo run -p tabellarius-web                  # http://localhost:5200

# 3. Optional: Angular dev server with live reload, proxying /api, /auth, /health, /downloads
cd FRONT && npm start                         # http://localhost:4220
```

To sign in through the dev server on port 4220, start the mock issuer and the host with the redirect URI `http://localhost:4220/auth/callback` (`MOCK_OIDC_REDIRECT_URI` and `OIDC_REDIRECT_URI`); the default `http://localhost:5200/auth/callback` lands on the host's own copy of the built site.

Against PostgreSQL, drop `DB_PROVIDER=InMemory` and set `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`, `DB_PASSWORD`; the schema is migrated at startup. Real-database adapter tests run when `TABELLARIUS_TEST_DATABASE_URL` points at a disposable database.

### Run the desktop app

```sh
cd apps/desktop && npm ci
npm run dev        # Angular dev server (port 4221) + Tauri window
npm run build      # Windows NSIS installer in target/release/bundle/nsis (unsigned)
```

The first run shows *Add your mail accounts*:

- **Gmail and other IMAP/SMTP providers**: email, password and servers (prefilled for common providers). Gmail, Yahoo, iCloud, Fastmail and AOL need an **app password** (for Gmail: Google Account › Security › 2-Step Verification › App passwords). Encrypted connections only (TLS or STARTTLS); plain connections are accepted only to `localhost` test servers.
- **Microsoft** (shown only in builds with `TABELLARIUS_GRAPH_CLIENT_ID`): use a Microsoft account already connected to Windows (work or school accounts are listed; a personal account is chosen in the Windows dialog), like Outlook, with no password to type and no token stored by Tabellarius; or *Use another account* to sign in in your browser (OAuth 2.0 + PKCE, loopback redirect `http://localhost:<port>/`, no client secret).

Every folder of every account shows in the folder pane (Favorites with the six usual folders on top, then each account's folder tree; *Hide folders* collapses it). Only those six folders sync with every sync; any other folder downloads its newest mail (500 messages, or 90 days on Microsoft accounts) the first time you open it, and what arrived since each time you open or sync it. *Move to…* (list toolbar, reading pane or the command palette) moves mail into any folder of its account. Updating from an earlier version keeps the downloaded mail: the local store is migrated in place.

If Windows cannot sign an account in (for example the Windows dialog "Something went wrong" with error `0x80048820` for a personal account), Tabellarius says so and continues in your browser; see "Troubleshooting" in docs/ARCHITECTURE.md.

Where things live (Windows): passwords and refresh tokens only in the **Windows Credential Manager** (`org.tabellarius.desktop`); account settings without secrets and the mail cache in `%LOCALAPPDATA%\org.tabellarius.desktop\mail-cache.sqlite3`, **encrypted** (SQLCipher, AES-256) with a key that only your Windows user can unlock (`cache.key`, wrapped with Windows DPAPI). Copied to another PC or Windows user, the files cannot be read; the app there starts empty and the accounts must be added again. Deleting both files resets the app's local data (mail is downloaded again by the next sync; accounts must be added again). A size-capped diagnostic log (status and error codes only, no personal data, never sent) is kept in `logs	abellarius.log` next to them. BitLocker / Device Encryption is still recommended. Details: "Mail engine" in docs/ARCHITECTURE.md.

Build-time settings of the desktop app (all optional):

| Variable | Effect |
|---|---|
| `TABELLARIUS_GRAPH_CLIENT_ID` | Application (client) id of the Microsoft Entra app registration (public client; redirect URIs `http://localhost` and `ms-appx-web://microsoft.aad.brokerplugin/<client id>` for accounts connected to Windows; see "Mail engine › Accounts" in docs/ARCHITECTURE.md). Without it the Microsoft option is hidden. |
| `TABELLARIUS_GRAPH_SCOPES` | Space-separated delegated scopes; default `offline_access User.Read Mail.Read Calendars.ReadWrite`. Add `Mail.ReadWrite` (mark read, move, delete) and `Mail.Send` (send) once the registration grants them. |
| `TABELLARIUS_STATS_URL`, `TABELLARIUS_PRIVACY_URL` | See "Privacy & statistics". |

Local end-to-end test against a real IMAP/SMTP server (GreenMail in Docker): see the header of `crates/tabellarius-mail/tests/greenmail.rs`.

### Install for users (one line, no administrator rights)

The website serves a PowerShell installer for the latest published build:

```powershell
irm https://<website>/install.ps1 | iex
# with options:
& ([scriptblock]::Create((irm https://<website>/install.ps1))) -NoDefenderExclusion
```

It downloads `/downloads/desktop.json` and the zip it names from the same site, checks size and SHA-256, installs `Tabellarius.exe` in `%LOCALAPPDATA%\Programs\Tabellarius`, adds a Start menu shortcut and an entry in *Settings > Apps*. Running it again updates in place; `-Uninstall` removes everything (and asks before deleting the app data in `%LOCALAPPDATA%\org.tabellarius.desktop`); `-DryRun` only shows what it would do.

**Microsoft Defender exclusion.** New, unsigned builds are sometimes quarantined by mistake. The installer therefore offers to exclude **only the installed executable file** (`%LOCALAPPDATA%\Programs\Tabellarius\Tabellarius.exe`) from Defender scans: never its folder, its data or the process, so every file the app opens or saves, such as mail attachments, is still scanned. It explains this first and asks for administrator rights for that single `Add-MpPreference -ExclusionPath` command only. Skip it with `-NoDefenderExclusion`; if you decline the prompt or your organization's policy forbids exclusions, the installation continues. `-Uninstall` removes the exclusion; you can also remove it in *Windows Security > Virus & threat protection > Manage settings > Exclusions*.

**New-mail notifications.** Mail that arrives while Tabellarius runs is announced with a Windows notification: sender and subject only (never the message text), several at once as one summary, and mail flagged by the security checks without its sender or subject. Nothing is announced for the first sync of an account, older mail being fetched, mail already read, spam or other folders, or the inbox you are looking at. Clicking a notification opens the message. *Settings › Notifications* has *Do not disturb* and a switch per account (kept in `notifications.json` in the app's data folder).

**Signatures.** *Settings › Mail › Signatures* keeps several named signatures per account, written with the same editor as messages (formatting, links and pictures embedded in the signature, never loaded from the web), with one default for new messages and one for replies and forwards. The composer adds the default (above the quoted text in replies) and its *Signature* button swaps or removes it; changing the sender account swaps a signature you have not edited. Signatures stay in the encrypted local store.

**Updates.** The installed app checks the same `desktop.json` 30 seconds after it starts and every 6 hours. When a newer version is published it shows a Windows notification (once per version) and a banner with *Update now* and *Later* (*Later* hides it until the next version). Builds made with an update public key (`TABELLARIUS_UPDATE_PUBLIC_KEY`, as the published ones are) first check the Ed25519 signature `desktop.json.sig` against the key compiled into the app and ignore a manifest whose signature is missing or wrong (the banner says the update was refused), so even a compromised web server cannot push a build. *Update now* downloads the zip into the app's data folder, refuses it unless its size and SHA-256 match `desktop.json`, puts the new files into `%LOCALAPPDATA%\Programs\Tabellarius` (same path, so the shortcut, the *Settings > Apps* entry and the Defender exclusion stay valid) and restarts the app. The swap is journaled: if the new version does not start, or the PC loses power half-way, the previous version is put back (at the latest on the next start); if even that fails, the banner asks you to run the installer again. A copy run from anywhere else only shows the banner with the hint to run the installer again. Installs of 0.2.x have no in-app updater: run the installer command once to get 0.3.0; from then on updates are offered in the app. Microsoft Store installs never check: the Store updates them. See "Update check" under [Privacy & statistics](#privacy--statistics) for what the request contains.

To publish a build, run `scripts/package-desktop.ps1 -OutDir <dir>` on Windows (CI does it, see below) and serve its output from the website's `wwwroot/downloads/`.

### Microsoft Store package (MSIX)

The Store build is an MSIX package of the same app. The package identity comes from Partner Center (*Product management › Product identity*) and is **never committed**: pass it as environment variables.

| Variable | Example | Purpose |
|---|---|---|
| `TABELLARIUS_MSIX_IDENTITY_NAME` | `12345Example.Tabellarius` | `Package/Identity/Name`. |
| `TABELLARIUS_MSIX_PUBLISHER` | `CN=00000000-0000-0000-0000-000000000000` | `Package/Identity/Publisher`. |
| `TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME` | `Example Publisher` | Publisher name shown by Windows. |
| `TABELLARIUS_MSIX_VERSION` | app version + `.0` | Optional; `x.y.z.0` (the Store needs the last part to be `0`). Default: the app version + `.0`. When set, `x.y.z` must equal the app version in `tauri.conf.json` or the build fails. |

```powershell
# Windows, with the Windows 10/11 SDK (makeappx, makepri) installed
$env:TABELLARIUS_MSIX_IDENTITY_NAME = '...'; $env:TABELLARIUS_MSIX_PUBLISHER = 'CN=...'
$env:TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME = '...'
powershell -ExecutionPolicy Bypass -File scripts/package-msix.ps1      # -> target/msix/Tabellarius_<version>_x64.msix
```

Upload the **unsigned** `.msix` to Partner Center: the Microsoft Store signs it, so no code-signing certificate is needed. For a local sideload test add `-TestSign` (self-signed certificate with the publisher as subject); installing it needs that certificate in `Cert:\LocalMachine\TrustedPeople` (administrator) or Developer Mode. `-SkipBuild` reuses `target/release/tabellarius-desktop.exe`. After changing the app icon, regenerate the tile and logo images with `scripts/generate-msix-assets.ps1`. Store listing draft: [docs/store-listing.md](docs/store-listing.md).

## Configuration (website)

All configuration comes from environment variables, read in one place (`apps/web/src/config.rs`). Every setting has a safe production default except the database and sign-in values; a test boots the Production configuration with only the core variables.

| Variable | Default | Purpose |
|---|---|---|
| `APP_ENVIRONMENT` | `Production` | `Development` or `Production`. |
| `APP_LISTEN_ADDR` | `127.0.0.1:5200` | Address the host listens on. |
| `WEB_ROOT` | `wwwroot` | Folder with the built web frontend. |
| `DB_PROVIDER` | `Postgres` | `Postgres`, or `InMemory` (Development only). |
| `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`, `DB_PASSWORD` | port `5432` | PostgreSQL connection (required with `Postgres`). |
| `OIDC_ISSUER` | — | Issuer URL of the OpenID Connect provider (`https` in Production, as are all endpoints it advertises). Without the three `OIDC_ISSUER`/`OIDC_CLIENT_ID`/`OIDC_CLIENT_SECRET`, sign-in is unavailable. |
| `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET` | — | Confidential client registration. |
| `OIDC_REDIRECT_URI` | `http://localhost:5200/auth/callback` in Development | Must be `https` in Production. |
| `OIDC_POST_LOGOUT_REDIRECT_URI` | — | Where the provider returns after sign-out (`https` in Production). |
| `RUST_LOG` | `info` | Log filter. |
| `ADMIN_EMAILS` | — | Comma-separated emails allowed to open the usage statistics page (`/admin/stats`). The email must be verified by the sign-in provider. Empty = nobody. |
| `TELEMETRY_RATE_PER_MINUTE` | `120` | Usage-statistics events accepted per client IP and minute. |
| `ADMIN_SUBS` | — | Comma-separated provider subject ids (`sub`) also allowed to open `/admin/stats` (for providers without verified emails). Admin rights are re-checked on every request. |
| `TELEMETRY_MAX_NEW_INSTALLS_PER_HOUR` | `1000` | Global ceiling of new installs recorded per hour; extra ones are dropped (still answered `204`). |
| `AUTH_RATE_PER_MINUTE` | `30` | Requests to `/auth/login` and `/auth/callback` per client IP and minute. |
| `MAX_PENDING_SIGN_INS` | `10000` | Unfinished sign-ins kept at once; beyond it sign-in answers `tabSignInBusy`. |
| `DB_SSLMODE` | `disable` on localhost, else `prefer` | Postgres TLS mode: `disable`, `allow`, `prefer`, `require`, `verify-ca` or `verify-full`. |
| `PUBLIC_BASE_URL` | origin of `OIDC_REDIRECT_URI` | Public `https` URL of the site, written into `/install.ps1`. Without both, the request's `Host` is used. |
| `SITE_OPERATOR_NAME`, `SITE_OPERATOR_EMAIL`, `SITE_OPERATOR_ADDRESS` | — | Who runs the deployment and its privacy contact, shown on the privacy policy (`/privacy`, `/es/privacy`) through `GET /api/legal/operator`. Unset values show `[operator details]`. |
| `PUBLIC_REPOSITORY_URL` | placeholder | **Build time** (`npm run build`): "View source" link on the site. |

Desktop build-time settings (environment variables when building the app): `TABELLARIUS_STATS_URL` (usage statistics endpoint, see below), `TABELLARIUS_PRIVACY_URL` (https link to the privacy policy opened from *Settings › Privacy & statistics*; default: `/privacy` on the statistics endpoint's site) `TABELLARIUS_UPDATE_URL` (https URL of the `desktop.json` the update check reads; default: `/downloads/desktop.json` on the statistics endpoint's site; a build with neither never checks) and `TABELLARIUS_UPDATE_PUBLIC_KEY` (base64 Ed25519 public key; when set, the app accepts only update manifests signed with the matching key; unset: development build, HTTPS + SHA-256 only).

## Privacy & statistics

The desktop app sends **anonymous usage statistics** so we can see how many installs exist, how often the app is opened and which versions are still in use. It is **on by default** and turned off with one switch: *Settings › Privacy & statistics › Send anonymous usage statistics* (it stops sending immediately).

Exactly five fields are sent, as JSON over HTTPS to `POST /api/telemetry/events`:

| Field | Example | What it is |
|---|---|---|
| `installId` | `0f8fad5b-d9cb-469f-a165-70867728950e` | Random UUID created on the first run with statistics on, stored in its own file `install_id` next to the settings file in the app's local data folder (`%LOCALAPPDATA%\org.tabellarius.desktop`; never inside the settings). |
| `sessionId` | `7c9e6679-7425-40de-944b-e07fc1f90ae7` | Random UUID for each launch. |
| `event` | `open` | `open` at start, `heartbeat` every 30 minutes, `close` at exit (given at most 2 seconds). |
| `version` | `0.4.4` | App version. |
| `os` | `windows` | Operating system family (`std::env::consts::OS`). |

No timestamps, names, emails, accounts, mail content, host names or settings are sent. The server stores only these fields plus its own receive times; it never stores IP addresses or User-Agents (the IP is used only for rate limiting, in memory). Sessions are deleted after 90 days and installs not seen for 13 months. Your reverse proxy may still log client IPs in its access log: the nginx example in `infra/` logs only a truncated address.

The statistics endpoint is public and unauthenticated, so the numbers are **best effort**: anyone can send events. Only `open` creates installs and sessions, a global hourly ceiling limits new installs, and requests are rate-limited per IP, but treat the dashboard as an indication, not an audit. Requests have a 20-second timeout, are never retried or queued, and redirects are not followed.

The full privacy policy (website sign-in data, retention, your rights) is published by the website at `/privacy` (Spanish: `/es/privacy`); keep it in sync with this section.

**Compiled out:** the endpoint is a build-time setting. Builds made without `TABELLARIUS_STATS_URL` (an `https://` URL, set by CI) contain no endpoint and never send anything; the Settings page says so.

### Update check

The desktop app (except Microsoft Store installs) also asks the website whether a newer version exists: a plain HTTPS `GET` of `/downloads/desktop.json` (plus `desktop.json.sig` in builds that check signatures) 30 seconds after it starts and every 6 hours, and, only when you click *Update now*, a `GET` of the zip it names. These requests carry **no identifiers**: no install id, no cookies, no query string, no User-Agent, nothing about you or your mail; the server sees only what any download shows (your IP address, in its access log). They are not part of the statistics and happen even with statistics turned off. Failures are silent (the diagnostic log gets a status code only). Builds without an update address (`TABELLARIUS_UPDATE_URL` or `TABELLARIUS_STATS_URL`) and Microsoft Store installs never check. The app remembers, in `update.json` in its data folder, the last version it notified you about, the version you put off with *Later* and how many checks in a row failed (after about a day of failures the banner says it cannot check).

## Self-hosting

Templates for systemd, nginx, the environment file and a deploy script are in [infra/](infra/README.md). `azure-pipelines.yml` is an example CI (any CI works). Its Windows job runs only when the pipeline variable `WINDOWS_POOL` names a Windows agent pool (set it in the pipeline's own variables; the job needs MSVC build tools on the agent, and installs Node and a pinned rustup without administrator rights): it builds the desktop app with the pipeline variables `TABELLARIUS_STATS_URL`, `TABELLARIUS_PRIVACY_URL`, `TABELLARIUS_GRAPH_CLIENT_ID` and, optionally, `TABELLARIUS_UPDATE_URL`, and the website artifact then ships it in `wwwroot/downloads/`. **Signed updates:** run `scripts/new-update-key.ps1` once, then add `TABELLARIUS_UPDATE_SIGNING_KEY` as a *secret* pipeline variable and `TABELLARIUS_UPDATE_PUBLIC_KEY` as a plain one; the job then publishes `desktop.json.sig` and compiles the public key into the app. A guard step fails the build when the public key is set without its matching signing key. Never commit the secret key; rotation is described under "Desktop updates" in docs/ARCHITECTURE.md. With `BUILD_MSIX=true` (and the `TABELLARIUS_MSIX_*` variables) it also builds the Store package.

## Contributing

This repository is public. Before your first commit, enable the privacy hooks:

```sh
git config core.hooksPath .githooks
```

They block commits whose diff or message contains absolute user paths, emails, phone numbers, IP addresses or private keys, and commits whose author email is not a no-reply address (set `git config user.email <id>+<login>@users.noreply.github.com`). Add any extra private terms (your project names, domains, usernames) to a `.privacy-denylist` file at the repository root, one per line — it is gitignored. Install [gitleaks](https://github.com/gitleaks/gitleaks) locally to add secret scanning to the hook; CI always runs both checks.

Audit the whole tree at any time:

```sh
bash scripts/privacy-check.sh --all
```

## License

MIT — see [LICENSE](LICENSE). Tabellarius is and will remain free and open source.
