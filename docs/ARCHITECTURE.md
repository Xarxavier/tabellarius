# Tabellarius architecture and contracts

This document is the contract between the website host, the web frontend, the desktop app and the OpenID Connect provider. Change it in the same commit as any code that changes a contract.

## Components

| Component | Where it runs | Responsibility |
|---|---|---|
| `crates/tabellarius-application` | Shared | Entities, ports (traits) and use cases. Depends on no other Tabellarius crate. |
| `crates/tabellarius-infrastructure-postgres` | Server | PostgreSQL adapters (sqlx) and the startup migrations. |
| `crates/tabellarius-infrastructure-memory` | Server (dev/tests) | In-memory adapters (`DB_PROVIDER=InMemory`). |
| `crates/tabellarius-infrastructure-oidc` | Server | OpenID Connect adapter (confidential client). |
| `crates/tabellarius-mock-oidc` | Tests / local dev only | Tiny OpenID Connect issuer. Never deployed. |
| `apps/web` (`tabellarius-web`) | Server | Composition root of the website: axum + tokio, `/auth/**`, `/api/**`, health, static frontend. |
| `crates/tabellarius-mail` | User's Windows PC | Mail engine: accounts, secrets (Credential Manager), encrypted local store (SQLCipher), IMAP/SMTP and Microsoft Graph sync, actions, calendar. |
| `crates/tabellarius-mail-security` | User's Windows PC | Security pipeline: MIME parsing, sanitized text bodies, hidden-content / phishing detector. |
| `apps/desktop/src-tauri` (`tabellarius-desktop`) | User's Windows PC | Tauri 2 desktop mail client: composition root of the mail engine, Tauri commands and events. |
| `FRONT/projects/web` | Browser | Angular website: landing, download page, account panel. Same origin as the API. |
| `FRONT/projects/desktop` | Desktop webview | Angular UI of the desktop app (Glass HUD). |

```
apps/web ──► application ◄── infrastructure-{postgres,memory,oidc}
apps/desktop ──► application, mail ──► mail-security   (adapters are chosen only in the apps)
```

### Why one Angular workspace with two applications

`FRONT/` is a single Angular workspace with the `web` and `desktop` applications. Both share one lockfile, one Angular version and `FRONT/shared/`, and CI installs and tests the frontend in one step. They are still separate build targets with separate entry points, so the desktop UI never ships website code and vice versa.

- `FRONT/shared/styles/tokens.css` + `base.css` — website tokens (neutral, landing design unchanged).
- `FRONT/shared/styles/hud-tokens.css` + `hud-base.css` — the approved desktop design "Glass HUD" (`design/mockups/app-prototype-b.html`): `--hud-*` tokens, accent pairs via `:root[data-accent]`, glow via `--hud-glow`, glass/edge primitives, CSS-only space backdrop. Only the desktop app loads them.
- `FRONT/shared/ui/` (import path `@tab/ui`) — reusable standalone, OnPush components: `tab-glass-card`, `tab-orb` (dock button), `tab-badge`, `ToastService` + `tab-toast-host` (undo), `tab-hud-alert`, `tab-command-palette`, `tab-gyro-loader`, `tab-empty-state`, `tab-icon`.
- Fonts (Sora, Inter, JetBrains Mono) are self-hosted from `@fontsource` packages through `angular.json` styles; the desktop app loads nothing from the network.

## Conventions shared by every server feature

- **Use case shape:** one module per use case under `crates/tabellarius-application/src/features/<area>/<use_case>.rs`, exposing `<X>Request`, `<X>Response` and `<X>Handler` with `async fn execute(&self, request) -> Result<<X>Response, AppError>`. Handlers receive ports as `Arc<dyn Trait>` in `new`. No mediator.
- **Endpoints:** one file per route under `apps/web/src/endpoints/<area>/`. Handlers are wired once in `apps/web/src/state.rs` (composition root).
- **Persistence:** plain SQL scripts in `crates/tabellarius-infrastructure-postgres/migrations/<NNNN>_<name>.sql`, embedded at compile time and applied at startup (sqlx migrator). Scripts are **frozen once committed** (sqlx stores their checksums and refuses edited scripts) and written to be **idempotent** (`create ... if not exists`). Tables live in schema `tabellarius`, `timestamptz` times, `uuid` ids generated in code (UUID v7). Queries are runtime SQL; no database is needed to build.
- **Tenancy:** every user-owned table has `user_id uuid not null references tabellarius.users(id) on delete cascade`, and every handler filters by the authenticated user id. A handler never accepts a user id from the request.
- **Errors:** use cases return `AppError` with a stable `ErrorCode` (`tab*`). The host answers the envelope `{"code": <http status>, "message": "tab<Code>", "msn": "tab<Kind>"}` with a real HTTP status: `400 tabBusinessException`, `401 tabUnauthorizedException`, `403 tabForbiddenException`, `404 tabNotFoundException`, `503 tabUnavailableException`, `500 tabGeneralError` (details are logged, never returned). The frontend mirrors the codes in `FRONT/projects/web/src/app/core/error-messages.ts`. Never rename a code.
- **Time:** inject the `Clock` port; never call `Utc::now()` in use cases.
- **Config:** environment variables only, read in `apps/web/src/config.rs` (the single config module).
- **JSON:** camelCase.

## Health

| Route | Result |
|---|---|
| `GET /health/live` | `200 ok` while the process is up (never touches the database). |
| `GET /health` | `200 ok` when the database answers, else `503` `tabDatabaseUnavailable`. |

## Sign-in (website)

Tabellarius owns no passwords or accounts. Users sign in through the platform's OpenID Connect provider; the website is a **server-side confidential client** (backend-for-frontend): the browser never sees a provider token.

### Provider registration (what the provider must offer)

| Item | Value |
|---|---|
| Discovery | `${OIDC_ISSUER}/.well-known/openid-configuration` (issuer must match exactly) |
| Client type | Confidential: `client_secret_basic` (or `client_secret_post`) |
| Grant | Authorization code, PKCE `S256` |
| Scopes | `openid profile email` |
| Redirect URI | `OIDC_REDIRECT_URI` (default in Development `http://localhost:5200/auth/callback`) |
| Post-logout redirect URI | `OIDC_POST_LOGOUT_REDIRECT_URI` (optional) |
| ID token | Signed (any algorithm advertised in `id_token_signing_alg_values_supported`, keys in `jwks_uri`) |
| Claims | `sub` (stable GUID), `email`, `email_verified`, `name` |
| Logout | `end_session_endpoint` (RP-initiated logout), optional |

### Flow

1. `GET /auth/login?returnUrl=/app` — `returnUrl` is kept only if it is a same-origin relative path (starts with one `/`, no `//`, no backslash, no whitespace/control characters, not under `/auth/`, at most 512 chars); otherwise `/app` is used. The server generates `state`, `nonce` and a PKCE verifier, stores a **login attempt** (hash of `state` → nonce, verifier, return URL; 10 minutes, single use) and answers `303` to the provider's authorization endpoint, setting the login cookie (`state`, HttpOnly, SameSite=Lax, 10 minutes).
2. The provider authenticates the user and redirects to `GET /auth/callback?code&state` (or `?error&state`).
3. The callback requires the query `state` to equal the login cookie (constant-time; binds the flow to the browser that started it), then **takes** the login attempt (deleted on read, so a replayed callback fails), exchanges the code with the PKCE verifier, and validates the ID token: signature against the JWKS (refreshed once on an unknown key, for key rotation), `iss`, `aud`, `exp`, and `nonce`.
4. The local user is created or updated by `sub` (`email`, `email_verified`, `name` refreshed on every sign-in). Any session the browser already had is revoked (no session fixation). A new session is created (a new token on every sign-in, the privilege event): random 256-bit token, stored only as its SHA-256 hash, with a per-session anti-CSRF token. The raw ID token is not kept. Absolute lifetime: 7 days; idle timeout: 24 hours (activity refreshes `last_seen_at`, written at most every 5 minutes).

Abuse limits: `/auth/login` and `/auth/callback` are rate-limited per client IP (`AUTH_RATE_PER_MINUTE`, 30; over it → redirect to `/?authError=tabTooManyRequests`); at most `MAX_PENDING_SIGN_INS` (10 000) unfinished sign-ins are kept (beyond → `tabSignInBusy`). Provider discovery and keys are cached; when the provider is unreachable the last good copy is used for up to 24 hours and failed refreshes are retried at most every 30 seconds, so an outage does not cost a 10-second timeout per request. In Production the issuer, the post-logout URI and every advertised endpoint must be `https`. Only the signing algorithms the provider advertises are accepted (`alg: none` and HMAC-signed ID tokens are rejected; tested).
5. Answer: `303` to the return URL, clearing the login cookie and setting the session cookie (HttpOnly, SameSite=Lax) and `XSRF-TOKEN` (readable by the frontend, SameSite=Lax).

On any failure in steps 1–4 the browser is redirected to `/?authError=<code>`: `tabSignInUnavailable` (no provider configured or discovery failed), `tabSignInStateMismatch`, `tabSignInExpired` (unknown, used or late state), `tabSignInDenied` (provider `error`), `tabSignInFailed` (code exchange or ID token validation failed). No session is created.

### Cookies

| Cookie | Content | Flags |
|---|---|---|
| `__Host-tab_session` | Session token | HttpOnly, Secure, SameSite=Lax, Path=/, 7 days |
| `__Host-tab_login` | `state` of the sign-in in progress | HttpOnly, Secure, SameSite=Lax, Path=/, 10 minutes |
| `XSRF-TOKEN` | Anti-CSRF token of the session | Secure, SameSite=Lax, Path=/ (not HttpOnly: the frontend echoes it) |

`Secure` and the `__Host-` prefix are always on in Production; in Development over plain http the names are `tab_session` / `tab_login` without `Secure`.

### Endpoints

| Method | Route | Result |
|---|---|---|
| GET | `/auth/login?returnUrl=` | `303` to the provider (or to `/?authError=...`). |
| GET | `/auth/callback` | `303` to the return URL with the session cookies (or to `/?authError=...`). |
| POST | `/auth/logout` | Header `X-XSRF-TOKEN` must equal the session's token, else `403` `tabCsrfTokenInvalid` (session kept). Deletes the session, clears the cookies, answers `200 { "logoutUrl": string \| null }`. `logoutUrl` is the provider's `end_session_endpoint` with `client_id` and `post_logout_redirect_uri` (no `id_token_hint`: the raw ID token is not stored; some providers then ask the user to confirm the logout); the frontend navigates there (or to `/` when null). Without a session: `200 { "logoutUrl": null }`. |
| GET | `/api/me` | `200 Me` or `401` `tabUnauthorized`. |
| GET | `/api/legal/operator` | Public. `200 { "name", "email", "address" }`, each a string or `null`, from `SITE_OPERATOR_NAME`, `SITE_OPERATOR_EMAIL`, `SITE_OPERATOR_ADDRESS` (optional; values over 300 characters, with control characters, or an email without `@` are treated as unset). Shown on the privacy policy, which displays `[operator details]` for every `null`. Operator identity is never hardcoded (public repository). |

`Me = { "id": uuid, "email": string|null, "emailVerified": bool, "displayName": string|null, "createdAt": ISO 8601 }`. The provider `sub` is not exposed.

`/auth/**` and `/api/**` answer `Cache-Control: no-store`. Every response carries `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, a restrictive `Permissions-Policy` and a CSP: `default-src 'self'; script-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'; style-src 'self'`. The HTML shell (`index.html`, served for every client-side route, `Cache-Control: no-cache`) gets a fresh random nonce per response: the host replaces `__CSP_NONCE__` in `<tab-root ngCspNonce="…">`, Angular puts it on its runtime `<style>` elements, and the CSP adds `style-src 'nonce-…'` (no `'unsafe-inline'`). Critical-CSS inlining is off in the web build because it relies on an inline `onload` handler. `base-uri` is `'self'`, not `'none'`, because the SPA needs `<base href="/">` for deep links. HTTPS deployments (`OIDC_REDIRECT_URI` is `https`) also send `Strict-Transport-Security: max-age=31536000; includeSubDomains`. Rate limits key clients by IP (IPv6 by /64), track at most a bounded number of clients, and trust `X-Forwarded-For` only from a loopback peer (its last entry). Expired sessions and login attempts are purged every 15 minutes.

## Privacy policy

`/privacy` (English) and `/es/privacy` (Spanish) are client-side routes of the website (`pages/privacy`), linked from the site footer and from the desktop app's Settings › Privacy & statistics. The text lives in `FRONT/projects/web/src/app/content/privacy.ts` and must describe what the code does today (sign-in data and retention, the five statistics fields and their retention, local desktop data, planned features marked as planned). Update both languages and `POLICY_UPDATED` with any change to what is collected or kept, together with README "Privacy & statistics". Operator details come from `GET /api/legal/operator`.

## Downloads

The download page and `/install.ps1` read `GET /downloads/desktop.json`, written by `scripts/package-desktop.ps1` next to the build it describes in `wwwroot/downloads/` (CI: the Windows job's `desktop` artifact, merged into the `web` artifact): `{ "version", "file", "sha256", "size", "date" }`, where `file` is `tabellarius-<version>-win-x64.zip` (portable `Tabellarius.exe` + `LICENSE.txt` + `README.txt`). `404` means nothing is published yet (`/downloads/**` is served from `wwwroot/downloads/` without the SPA fallback, so missing files are real 404s). Both consumers accept only that file-name shape (so the manifest cannot point outside `/downloads/`), a 64-hex SHA-256 and a positive integer size. Downloading needs no account.

### One-line installer (`GET /install.ps1`)

`irm https://<site>/install.ps1 | iex` (Windows PowerShell 5.1+). The host serves `apps/web/src/install/install.ps1` (embedded at compile time, ASCII only) as `text/plain`, `Cache-Control: no-cache`, with `'{{SERVER_URL}}'` replaced by the site URL: `PUBLIC_BASE_URL`, else the origin of `OIDC_REDIRECT_URI`, else the request's `Host` (https unless loopback). The URL passes a character whitelist (no quotes, spaces, `$`, backticks or newlines), must be https (http only for loopback) without credentials, query or fragment, and is injected as a PowerShell single-quoted literal; anything else renders an empty URL and the script refuses to run.

The script (strict mode, everything inside one script block so `iex` leaves nothing behind, TLS 1.2 on PS 5.1): downloads `desktop.json`, validates it, downloads the zip with a 30 s stall timeout and 3 retries (no retry on 4xx), checks size and SHA-256 before anything is installed, installs into `%LOCALAPPDATA%\Programs\Tabellarius` (closing a running copy from that path first), saves itself there as `uninstall.ps1`, creates `Tabellarius.lnk` in the user's Start menu and the `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Tabellarius` entry (Settings > Apps, uninstall runs `uninstall.ps1 -Uninstall`). Updates reuse the same path. `-Uninstall` removes the files, shortcut, entry and the Defender exclusion it added, and asks before deleting the app data. `-DryRun` validates the manifest and prints the plan without downloading the app or changing anything. Tests: `apps/web/tests/install_script.rs` parses the served script and runs `-DryRun` / `-Uninstall -DryRun` against the test host with Windows PowerShell (skipped elsewhere).

**Microsoft Defender exclusion** (opt-out with `-NoDefenderExclusion`): new unsigned builds can be quarantined by mistake, so the installer offers `Add-MpPreference -ExclusionPath <full path of the installed Tabellarius.exe>`, exactly one file. Never the folder, the data folder or `-ExclusionProcess` (a process exclusion would stop scanning of every file the app opens, such as mail attachments). It prints what is excluded and why, then elevates only that command (`Start-Process powershell -Verb RunAs -EncodedCommand`, the path as an escaped single-quoted literal) after verifying the download and before copying the executable into place. Declined UAC, Defender not running, or a policy that refuses exclusions: the install continues and prints how to restore from quarantine. A registry value in the uninstall entry records the exclusion, so updates (same path) do not ask again and `-Uninstall` removes it with the same single elevated command.

## Usage statistics

Anonymous usage statistics from the desktop app: on by default, one switch to turn off, compiled out of builds without `TABELLARIUS_STATS_URL`. What is sent and why: README, "Privacy & statistics".

### Client (`apps/desktop/src-tauri/src/stats`, Rust, not the webview)

- Setting `usage_stats` (`true`/`false`, absent until the user chooses) in `settings.json`; absent means `DEFAULT_USAGE_STATS` (`true`, policy "on by default"). Switching to opt-in is one line (`DEFAULT_USAGE_STATS = false`) plus mounting the ready first-run prompt `tab-stats-prompt` (`shell/stats-prompt.ts`, shown while `asked` is false). `settings.json` lives in the app's local data folder; the install id lives in its own file `install_id` next to it (random UUID v4, created on the first run with statistics on; unreadable/invalid → regenerated; not writable → nothing is sent).
- Events: `open` at start, `heartbeat` every 30 min, `close` at exit sent on a separate thread with a hard 2 s wall-clock cap. Turning the switch off stops at once (no `close`); turning it on starts with `open`.
- Transport: HTTPS only, 20 s timeout, no redirects followed, no retries, no queue, User-Agent `tabellarius/{version}`.
- Tauri commands: `stats_info` → `{ available, enabled, asked, fields }`, `stats_set_enabled(enabled)`.
- Location: the app's local data folder (`app_local_data_dir`, `%LOCALAPPDATA%\org.tabellarius.desktop` on Windows), never roaming (an install id must stay on one machine) and never the install directory (read-only when packaged). Under MSIX, Windows redirects it into the package's private storage, which uninstalling removes.

### Server

| Method | Route | Result |
|---|---|---|
| POST | `/api/telemetry/events` | Public. Body (≤ 1 KB) exactly `{ "installId", "sessionId", "event", "version", "os" }` (unknown fields refused). `204`. Invalid → `400 tabInvalidTelemetryEvent` (GUIDs non-empty and not nil; `event` ∈ open/heartbeat/close after trim + lowercase; `version` ≤ 64 chars and SemVer 2.0; `os` matches `^[a-z0-9_]{1,16}$`). Over 1 KB → `413 tabPayloadTooLarge`. Over `TELEMETRY_RATE_PER_MINUTE` (120) per client IP → `429 tabTooManyRequests`; the client IP is the TCP peer, or the last `X-Forwarded-For` entry only when the peer is loopback (the local reverse proxy). A session id already owned by another install → `409 tabTelemetrySessionConflict`. Only `open` creates installs and sessions; `heartbeat`/`close` for an unknown session are accepted (`204`) and ignored. New installs beyond `TELEMETRY_MAX_NEW_INSTALLS_PER_HOUR` (1000, global) are dropped, still `204`. The endpoint is unauthenticated: numbers are best effort. |
| GET | `/api/admin/stats` | Signed-in user whose **verified** email is in `ADMIN_EMAILS`, or whose provider `sub` is in `ADMIN_SUBS` (default: nobody), checked on every request. `401` signed out, `403 tabAdminOnly` otherwise. `200 { activeNow, activeSessions, totalInstalls, activeInstalls24h, activeInstalls7d, newInstalls7d, versions: [{ version, installs }], opensPerDay: [{ date, sessions }] (30 UTC days, oldest first), recentSessions: [{ installId (8 chars), version, os, openedAt, lastSeenAt, closedAt, active, state: open/closed/lost }] (50) }`. |

Storage (migration `0002_telemetry.sql`): `telemetry_installs(install_id pk, first_seen_at, last_seen_at, version, os)` and `telemetry_sessions(session_id pk, install_id fk on delete cascade, version, os, opened_at, last_seen_at, closed_at)`, indexed on `install_id` and `last_seen_at`. Server timestamps only; IP and User-Agent are never stored. `open` upserts the install and the session in one transaction with `INSERT … ON CONFLICT`; `heartbeat`/`close` only update an existing session of the same install (`close` sets `closed_at`); the session update only matches the same install, so concurrent first events cannot fail or cross installs (no retry loop needed). Definitions: *active* = session not closed and seen within 45 minutes; *lost* = not closed and not seen for longer; *versions* = installs seen in 30 days grouped by their latest version. A daily job deletes sessions older than 90 days and installs not seen for 13 months.

The admin page is `/admin/stats` in the website (not linked, `noindex`): tiles, opens per day (30 days, with a table alternative), versions, recent sessions; refresh button and 60 s auto refresh.

## Desktop app

`apps/desktop` is a Tauri 2 app whose UI is `FRONT/projects/desktop`: the full "Glass HUD" shell (custom title bar with the Ctrl+K command bar, icon dock with account orbs, folder pills, stacked message cards, reading sheet with the security HUD, compose, sync overlay with the gyroscope loader, assistant panel with confirmation cards, settings, vault lock screen, empty states) backed by the mail engine through Tauri commands (see "Mail engine"). The shipped build contains no sample data: the first run shows the add-account flow. Demo data and in-memory stores live under `FRONT/projects/desktop/src/app/testing/` and are imported by tests only. The vault lock screen is still a UI lock (`InMemoryVault`); secrets are protected by the Windows Credential Manager.

### Desktop UI structure (`FRONT/projects/desktop/src/app`)

| Piece | Role |
|---|---|
| `mail/mail-store.ts` — `MailStore` (abstract class, DI token) | Mailbox port: accounts, messages (signals), `move`/`markRead`/`trustSender`/`untrustSender`/`saveDraft`/`discardDraft`/`send` (each returns an undo), `trustedSenders` (signal), `sync(onProgress)`. |
| `mail/tauri-mail-store.ts`, `calendar/tauri-calendar-store.ts` | The stores over the Tauri commands (`tauri-bridge.ts`, fakeable in tests): optimistic changes that revert with a toast on failure; permanent deletes, sends, draft discards and event deletes wait for the toast's undo window (`TOAST_LIFETIME_MS`) before the command runs, so Undo really cancels. |
| `mail/add-accounts.*`, `mail/mail-accounts.ts` | First-run / Settings add-account flow (Microsoft, Gmail, other IMAP/SMTP) and account removal. |
| `testing/` | In-memory stores and demo data, for unit tests only. |
| `vault/vault.ts` — `Vault` | App lock port (`state`, `unlock`, `lock`): hides the app until unlocked; `InMemoryVault` accepts any non-empty password. It encrypts nothing: secrets are protected by the Windows Credential Manager. |
| `mail/mailbox-view.ts`, `mail/mail-actions.ts`, `mail/sync.service.ts` | UI state (scope, folder, filter, selection, checked), actions with toasts + undo, sync orchestration. |
| `shell/` | `KeyboardService` (app-wide shortcuts), `Appearance` (accent, glow, star drift, density; stored locally; pauses animations while the window is hidden), palette item builder, dock, settings (including Language), sync overlay, `snap-maximize.ts` (Snap Layouts on the maximize caption button). |
| `i18n/` — `I18n`, `t` pipe, `catalog/*.ts` | Runtime English/Spanish UI text (see "Languages" below). |
| `mail/message-list.*` | Virtualized list: CDK virtual scroll with a variable-size strategy (row heights per density and meta row in `ROW_HEIGHTS`) so thousands of messages render only what is visible. |

Every component is standalone with `OnPush` change detection and signal state. Accessibility follows the prototype: labelled controls, roving tabindex in the list (arrows, Home/End, Delete, X), combobox/listbox palette with `aria-activedescendant`, focus restored after dialogs, `prefers-reduced-motion` disables animation (and the sync runs faster).

Visual density follows the approved B2 refinements (`design/mockups/app-prototype-b2.html`): 18 px icons (14 px small), list avatars 32 px (28 px compact), dock 64 px with 36 px orbs and icons, folder pills 32 px high, smaller badges and dots, a density toggle in the list header, and click targets of at least 32 px. The sizes are `--hud-*` tokens in `FRONT/shared/styles/hud-tokens.css`.

**Title bar (option B, custom):** the Glass HUD title bar keeps the command bar in the caption row; the three caption buttons use the standard Windows geometry (46 × 32 px each, flush to the top-right corner, red close hover `--hud-caption-close`). The maximize button carries `[tabSnapMaximize]`, which reports its rectangle to the Rust side (`window_caption_layout`) so Windows 11 shows Snap Layouts over it; Windows' hover/pressed state comes back as the `.is-hover`/`.is-pressed` classes, styled like `:hover`/`:active`. **Window corners:** the window stays opaque and undecorated with the native shadow (`"shadow": true` in `tauri.conf.json`), which on Windows 11 makes DWM round the window itself with an 8 px radius; the shell applies the same radius (`--hud-radius-window`) so content follows the corners. A transparent window is not needed (and would lose the native shadow and resize border).

### Languages (runtime i18n)

The desktop UI is in English and Spanish and switches **at runtime, without a rebuild**. `@angular/localize` was not used because it compiles one bundle per locale (a switch would mean reloading another build, and the Tauri app embeds a single frontend). Instead a small signal-based service does it:

- `i18n/i18n.ts` — `I18n`: `preference` (`system` / `en` / `es`), `systemLanguage`, `language`, `locale` (`en-GB` / `es-ES`, used for every date, time and number through `Intl`), `t(key, params)`, `parts(key, params)` (a message split around placeholders left as slots, so templates can render `<code>` and other elements in each language's word order), `dateFormat(options)` (cached `Intl.DateTimeFormat`) and `error(e)`. Reading `t()` in a template or `computed` re-renders when the language changes; the `t` pipe (impure) does the same in templates.
- Catalogs: `i18n/catalog/{shell,mail,calendar,errors}.ts`, each an English object (`as const`, the source of keys) plus its Spanish `Translation<…>`; the compiler rejects a missing or extra key and a plain/plural mismatch. Keys are prefixed by area. Plurals are `{ one, other }` (ICU-like, selected with `Intl.PluralRules`); `{n}` and other numeric params are formatted for the locale. A spec checks that every Spanish entry uses the same placeholders as the English one.
- Default: the OS display language from the Rust command `app_locale` (`src-tauri/src/locale.rs`, `sys-locale` crate: GetUserDefaultLocaleName on Windows), then `navigator.language`; any tag starting with `es` is Spanish, anything else English. The choice (Settings › Language: Match system / English / Español, or the Ctrl+K command "Language: …") is stored in local storage (`tabellarius.language`, same mechanism as the appearance settings) with the last OS language seen, so the next start renders in the right language at once. `<html lang>` follows the language.
- Spanish is neutral and formal (usted or impersonal forms).
- **Never translated:** mail content (subjects, bodies, names, addresses, file names, links), event data, account labels and the exact list of usage-statistics fields (it is the disclosure Rust sends).
- **Rust text:** errors come as `{ code, message }`. English shows Rust's message (worded for people and the most specific); Spanish maps the stable `tab*` codes (`catalog/errors.ts`) and falls back to Rust's message for an unknown code. Security findings are typed data and are worded entirely in the UI (kinds, hiding techniques, Unicode categories, unchecked reasons); the banner title and summary come from the verdict, not from `SecurityAssessment.headline`/`summary`. An attachment's English `blockedReason` is replaced by a localized generic reason.
- Shared components (`@tab/ui`) take their chrome text (palette, toasts) from the `UI_TEXT` token; the desktop app provides it from `I18n` (`provideUiText()`).

### Security findings (UI model)

`mail/security.ts` defines what the detector will produce for each message; the UI only renders it, as text:

```ts
SecurityAssessment = { verdict: 'suspicious' | 'caution' | 'informational', headline, summary, findings: Finding[], hiddenLayers: HiddenLayer[] }
Finding =
  | { kind: 'lookalikeDomain', severity, domain, imitates, substitutions: [{ found, imitates, script }] }
  | { kind: 'linkMismatch',    severity, shownUrl, actualUrl }
  | { kind: 'hiddenText',      severity, technique, wordCount, invisibleCharacters }
  | { kind: 'riskyAttachment', severity, fileName, actualExtension, actualType, disguisedAs }
  | { kind: 'trustedSenderAuthFailed', severity: 'critical', failed: ('spf' | 'dkim' | 'dmarc')[] }   // trusted senders only
severity = 'info' | 'warning' | 'critical'   // 'info' only for trusted senders (see below)
technique = 'zeroFontSize' | 'whiteOnWhite' | 'zeroWidthCharacters' | 'offscreen'
HiddenLayer = { technique, wordCount?, segments: ({ kind: 'text', text } | { kind: 'invisible', name, codePoint })[] }
```

Message bodies arrive as a sanitized structure (`paragraphs → text | lineBreak | blockedLink`), never HTML. The UI renders everything with text interpolation (no `innerHTML` anywhere for mail content); look-alike characters (Cyrillic, Greek) are highlighted from the text itself. `crates/tabellarius-mail-security` produces this shape (camelCase JSON, `kind`-tagged). Besides the kinds above it emits `invisibleUnicode { category: bidi|zeroWidth|unicodeTags|controls|variationSelectors|blankLookalike, count }`, `alternativeMismatch { missingWords }` (the text/plain part says materially more than the HTML a reader sees), `senderMismatch { reason: displayNameSpoof|replyToMismatch, shown, actual }` and `unchecked { reason: unparsedHtml|uncheckedCss|linksTruncated|manyAttachments }`; hiding techniques also include `notDisplayed`, `transparent`, `clipped`, `htmlComment`. HTML is parsed with html5ever (through `scraper`), so misnesting and implied end tags behave as in browsers; work on hostile input is bounded (size, depth, counts). Verdict: `suspicious` with any critical finding or two or more findings, else `caution`. `verified` is true only when the topmost `Authentication-Results` header (added by the receiving server) says `dmarc=pass`. The detector also exposes `auth: { spf, dkim, dmarc: pass | fail | none | other } | null`, read from that same topmost header and only when its authserv-id is trusted for the account (`InspectLimits.trusted_auth_servers` / `trust_unnamed_auth_results`); a forged or lower header is ignored. `authChecked` is false on results stored before `auth` existed.

**Trusted senders.** The user can trust a sender's exact From address, per account (`trusted_senders` in the mail cache). The address is normalized: trimmed, angle brackets removed, ASCII lower-cased, a non-ASCII domain label replaced by its punycode form with no Unicode case folding or compatibility mapping (so a look-alike such as a Cyrillic "а" or a fullwidth letter never matches the ASCII address it imitates). The display name and the domain alone never match. Trust is applied by the engine when messages are read (`tabellarius_mail_security::apply_trusted_sender`; `MessageDto.security` already reflects it and `trustedSender` says so), so trusting or untrusting never rescans:
- Authentication failed (`auth` reports `spf=fail`, `dkim=fail` or `dmarc=fail`): trust does not apply; every finding keeps its severity and a critical `trustedSenderAuthFailed { failed: ["spf" | "dkim" | "dmarc"] }` is added ("likely spoofed"). `softfail`, `neutral`, `none` or a missing header are not failures.
- Otherwise: findings about the From identity (look-alike From domain or display-name words, `senderMismatch.displayNameSpoof`) are dropped; `riskyAttachment` stays critical (the attachment stays blocked and the message suspicious); every other finding — hidden content, invisible characters, the text/plain mismatch, `linkMismatch`, `replyToMismatch`, `unchecked` — becomes `info`: still listed and its hidden layers still shown under "Show what was hidden", but it no longer drives the verdict. `linkMismatch` is kept visible on purpose (tracking redirects are common in legitimate newsletters; links are never clickable anyway). With only `info` findings the verdict is `informational`: no SUSPICIOUS badge or banner, and the reading sheet shows a quiet "You trust this sender" note with the reveal.
- A trusted sender's result stored before `auth` existed (`authChecked: false`) is scanned again from the cached raw copy (or fetched again when opened); until then it is shown as the detector made it, never trusted blindly.

Verdict over the remaining findings: `suspicious` with any critical one or two or more non-`info` ones, `caution` with one warning, `informational` when all are `info`.

### Calendar (`FRONT/projects/desktop/src/app/calendar`)

Tabellarius replaces Outlook, so the desktop app has a calendar next to mail (dock switch Mail / Calendar; Ctrl+K has calendar actions, view switches and event search).

- **Model (RFC 5545):** `CalendarEvent` keeps the iCalendar `UID`, wall-clock `start`/`end` with an IANA `tzid` (TZID; `null` = floating all-day), `rrule` (FREQ DAILY/WEEKLY/MONTHLY/YEARLY, INTERVAL, BYDAY for weekly, COUNT, UNTIL), `exdates` (EXDATE), `overrides` keyed by RECURRENCE-ID (moved occurrences), `sequence`, organizer/attendees with PARTSTAT, reminders (VALARM minutes) and the user's own reply. Calendars belong to accounts, with a color and a visibility toggle.
- **Port:** `CalendarStore` (abstract class) mirrors `MailStore`: signals for calendars and events; `create`/`update`/`delete`/`deleteOccurrence`/`move`/`respond`, each returning an undo. `InMemoryCalendarStore` holds demo data; CalDAV (VEVENT over WebDAV) and Microsoft Graph (`/me/events`, `patternedRecurrence`) adapters replace it later, on the Rust side behind Tauri commands.
- **Time zones:** recurrence is expanded on the event's wall clock in its own zone, then converted to instants with the platform's IANA database (`Intl`), so a 09:00 weekly meeting stays at 09:00 across DST. Nonexistent times (spring forward) use the offset before the gap; ambiguous times (fall back) take the first occurrence (RFC 5545 3.3.5). Views render in the display zone (Settings › Calendar). Expansion is capped at 10,000 candidates and skips ahead for open-ended rules.
- **Views:** day, work week, week (24 h grid, all-day lane, overlap columns, Glass HUD now-line), month (6 × 7), agenda (30 days); mini-month navigator; calendars per account with show/hide. Events move/resize by drag (15-minute snap) or keyboard (Alt+Arrows move by 15 min / 1 day, Alt+Shift+Up/Down resize, Delete removes, Enter opens). Moving one occurrence of a series stores an override. The event sheet edits title, all-day, start/end, time zone, repetition (daily, weekdays, weekly, monthly, yearly; interval; count/until), location, attendees, reminder, calendar and notes, with a conflict hint; recurring events are edited as a series.
- **Invitations:** the mail detector (`tabellarius-mail-security`, `mime.rs` + `calendar.rs`) keeps the first calendar part (`text/calendar`, `application/ics` or a `.ics` file, at most 256 KiB, also when it is the whole message) whose METHOD is REQUEST, CANCEL or REPLY as `Message.invite`. That part is the RSVP card, not an attachment: it is left out of the attachment list unless it was sent as a named file (`Content-Disposition: attachment; filename=…`, e.g. Google's `invite.ics`), which stays listed so it can be saved. It never suppresses the body: `multipart/alternative` bodies come from the HTML or plain part as usual, and a message whose only text is the invitation (Outlook sends some as a single `text/calendar` part) shows the event's DESCRIPTION (unescaped, as plain text; `X-ALT-DESC` HTML is ignored, never rendered). Attachments without a file name are named from their type (`invite.ics`, `message.eml`, `attachment.pdf`, …, else `attachment.bin`). `calendar/ics.ts` parses the invitation only when shown: one event (the master VEVENT; RECURRENCE-ID exceptions of the same UID are tolerated and ignored, a lone exception is read as a single event); limits 256 KB, 5,000 lines, 8 KB per unfolded line (an over-long DESCRIPTION is cut at 64 KB, over-long `X-` lines are dropped), 100 VEVENTs, 200 attendees, 2,000 characters per text field (10,000 for the description), 4 nesting levels; control and bidi characters stripped; `X-*` properties ignored; quoted parameter values may contain `:` and `;`. Times: UTC (`Z`); TZIDs, quoted or not, that are IANA names (also behind a vendor prefix such as `/example.org/…/Europe/Madrid`) or Windows zone names (Outlook/Exchange, mapped to IANA by `calendar/windows-zones.ts`, the CLDR `windowsZones` territory "001" table); otherwise the invitation's own VTIMEZONE (its `X-LIC-LOCATION` when that is an IANA name, else its STANDARD/DAYLIGHT observances — DTSTART, TZOFFSETFROM/TZOFFSETTO, yearly RRULE with BYMONTH/BYDAY/BYMONTHDAY/UNTIL, RDATE — evaluated to an instant and kept in UTC); floating times (in the display zone); VALUE=DATE and Outlook's `X-MICROSOFT-CDO-ALLDAYEVENT` midnights as all-day. A DTEND in another zone is converted to the start's zone. Errors are values and name the property that failed (e.g. "unknown time zone (TZID) in DTSTART"), shown as "could not be read safely (…)"; the body and the other attachments are unaffected. The reading sheet shows an RSVP card (Accept / Tentative / Decline) for a REQUEST that adds or updates the event in the account's default calendar; an older SEQUENCE never overwrites a newer one; declined events are hidden. A CANCEL shows "meeting cancelled" and a REPLY shows each attendee's answer, both for information only. The organizer's zone is mentioned when its clock differs from the display zone. **Nothing is added or removed automatically**, and invitations in messages flagged by security show the warning and cannot be answered until the user trusts the sender. The mail cache records the detector version (`meta` table); results stored by an older version that a detector fix changes (messages with an invitation or an unnamed attachment) are inspected again from the kept raw message.

### Webview CSP

`default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. Angular inserts component styles as `<style>` elements without a nonce, so Tauri is told not to add nonces to `style-src` (`dangerousDisableAssetCspModification: ["style-src"]`; a nonce would disable `'unsafe-inline'` and drop every component style). Scripts keep Tauri's nonces and `'self'` only. Remote content (mail images, links) is never loaded by the webview.

Build: `cd apps/desktop && npm ci && npm run build` (runs `npm run build:desktop` in `FRONT/`, then the Tauri bundler; NSIS installer in `target/release/bundle/nsis/`). The installer is **unsigned**: code signing (Authenticode certificate, and Tauri updater keys if auto-update is added) is out of scope for now, so Windows SmartScreen warns on first run. Signing keys must never be committed (see `.gitignore`).

### Microsoft Store (MSIX)

The Store build is an **MSIX package of a full-trust desktop app** (`Windows.FullTrustApplication`, capabilities `runFullTrust` + `internetClient`, `Windows.Desktop` 10.0.17763.0+, x64). Pieces:

- `apps/desktop/msix/AppxManifest.xml.template`: the manifest with `{{...}}` placeholders. The package identity belongs to the Partner Center account and is **never committed**; `scripts/package-msix.ps1` fills it from `TABELLARIUS_MSIX_IDENTITY_NAME`, `TABELLARIUS_MSIX_PUBLISHER` (`CN=...`), `TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME` and `TABELLARIUS_MSIX_VERSION` (`x.y.z.0`; the Store requires the last part to be `0`; default: the app version + `.0`). A value that is the literal `$(NAME)` (an unset Azure Pipelines variable) counts as unset.
- `apps/desktop/msix/Assets`: Square44x44 (scale-100/200, targetsize-16/24/32/48/256 and their `altform-unplated` variants), Square150x150, Wide310x150, StoreLogo and SplashScreen (scale-100/200), generated from `src-tauri/icons/icon.png` by `scripts/generate-msix-assets.ps1` (rerun and commit when the icon changes).
- `scripts/package-msix.ps1` (Windows PowerShell 5.1+): builds the release exe (`npm run build:exe`, i.e. `tauri build --no-bundle`; `-SkipBuild` reuses it), stages `target/msix/layout` (`Tabellarius.exe`, `Assets`, `AppxManifest.xml`), indexes the assets into one `resources.pri` (`makepri`, resource-pack splitting disabled because a single `.msix` never loads split PRI files), and runs `makeappx pack /d <layout> /p target/msix/Tabellarius_<version>_x64.msix /o`, which validates the manifest. The latest Windows SDK under `Program Files (x86)\Windows Kits\10\bin` is used. Build-time app settings (`TABELLARIUS_STATS_URL`, `TABELLARIUS_PRIVACY_URL`) are read from the environment as for any build.
- Signing: Store packages are uploaded **unsigned**; the Microsoft Store signs them (free). `-TestSign` signs with a self-signed certificate whose subject equals the publisher (created in `Cert:\CurrentUser\My`, public part exported next to the package) for local sideload tests only. Windows only trusts it from `Cert:\LocalMachine\TrustedPeople` (administrator) or with Developer Mode; `CurrentUser\TrustedPeople` is not enough (`0x800B0109`). Unsigned packages cannot be sideloaded at all (`-AllowUnsigned` refuses packages with executables).
- Packaged-app constraints: the install directory is read-only, so the app writes only to its local data folder (see Usage statistics); the frontend is embedded in the exe, which links the C runtime statically (only system DLLs and the UCRT are imported), so the package needs no framework dependency. WebView2 must be present: it ships with Windows 11 and current Windows 10; MSIX cannot run the WebView2 bootstrapper.
- CI: the optional `msix` job in `azure-pipelines.yml` (`BUILD_MSIX=true`, Windows agent) builds it from pipeline variables and publishes the `msix` artifact.

The privacy policy link in Settings opens a build-time URL in the default browser (Rust command `open_privacy_policy`; the UI cannot pass a URL): `TABELLARIUS_PRIVACY_URL` (https), else the origin of `TABELLARIUS_STATS_URL` + `/privacy`; builds with neither show where to find it instead. Commands: `privacy_policy_url` → `string | null`, `open_privacy_policy`.

The window has no native decorations (custom title bar, `data-tauri-drag-region`); its capability is `core:default` plus `core:window:allow-minimize`, `allow-toggle-maximize`, `allow-close` and `allow-start-dragging`.

`app_locale` → `string | null`: the OS display language as a BCP 47 tag (POSIX forms like `es_ES.UTF-8` normalized), used as the UI's default language. Dragging and double-click maximize come from Tauri's drag-region script (`start_dragging` posts the system caption drag, so edge snapping works); the native window keeps `WS_THICKFRAME | WS_MAXIMIZEBOX` (only the frame is removed), which Snap, Win+Z and Aero Snap require.

Windows 11 Snap Layouts on the custom maximize button (`apps/desktop/src-tauri/src/window_snap.rs`, UI directive `tabSnapMaximize` in `FRONT/projects/desktop/src/app/shell/snap-maximize.ts`): Windows shows the snap flyout only for a window that answers `WM_NCHITTEST` with `HTMAXBUTTON`, but the WebView2 child covers the client area and its input windows belong to the browser process, so the main window procedure never sees the cursor there; WebView2 non-client regions (`app-region`) only support dragging in windowed hosting, which Tauri uses (the maximize region kind needs composition hosting). The app therefore places a small invisible child window of its own (class `TabellariusSnapMaximize`, top of the z-order, never painted) exactly over the HTML button. It answers `HTMAXBUTTON`, handles press/release like a native caption button (release inside posts `SC_MAXIMIZE`/`SC_RESTORE`) and reports hover/pressed to the UI, since the webview no longer gets the mouse there. Keyboard activation still reaches the HTML button. Contract: command `window_caption_layout({ maximize: { x, y, width, height } | null })` in CSS px relative to the webview's client area, sent on load, resize and DPI change (the Rust side scales by the window's scale factor, covering partial pixels; `null` hides the overlay); event `window://caption-state` with `{ maximize: "normal" | "hover" | "pressed" }`. The command is a no-op on other platforms and needs no capability entry (application commands are allowed by default). The overlay and the window-owned Web Account Manager dialog ("Mail engine › Accounts") are the only `unsafe` code in the workspace: the desktop crate sets `unsafe_code = "deny"` instead of the workspace `forbid`, and only `window_snap::native` and `wam::windows_impl::native` opt in.

### Desktop sign-in (design, not implemented)

The desktop app is an OpenID Connect **public client** (it cannot keep a secret), following RFC 8252 (OAuth 2.0 for Native Apps):

1. The app generates `state`, `nonce` and a PKCE `S256` verifier, binds a loopback listener on `127.0.0.1` with an ephemeral port, and opens the **system browser** (never an embedded webview, so the app never sees the user's password and existing provider sessions are reused) at the authorization endpoint with `redirect_uri=http://127.0.0.1:<port>/callback`.
2. The listener accepts exactly one request on `/callback`, checks `state`, shows a "you can close this tab" page and shuts down (timeout: 5 minutes).
3. The app exchanges the code with the verifier (no client secret) and validates the ID token exactly as the website does (issuer, audience, signature/JWKS, expiry, nonce).
4. Tokens are stored with the OS credential store (Windows Credential Manager via DPAPI), never in plain files. Refresh tokens, if the provider issues them to public clients, are rotated.
5. Sign-out clears the local tokens and opens the provider's `end_session_endpoint` in the system browser.

Provider requirements: a public client registration that allows loopback redirect URIs on any port (RFC 8252 section 7.3) for `http://127.0.0.1/callback`. Fallback when loopback is blocked: a private-use URI scheme redirect (`org.tabellarius.desktop:/callback`) registered by the installer and delivered through the Tauri deep-link plugin.

What exists now: `apps/desktop/src-tauri/src/auth.rs` (`loopback_redirect_uri`, `is_loopback_redirect`, and the `sign_in` command returning `tabSignInUnavailable`).

## Mail engine (`crates/tabellarius-mail`)

Runs inside the desktop app, on the user's PC. Mail and events go directly between the provider and the PC; no Tabellarius server is involved.

### Data locations and secrets

| What | Where |
|---|---|
| Passwords (IMAP/SMTP) and Microsoft refresh tokens (browser sign-in; accounts connected to Windows have none: Windows keeps their credentials) | **Windows Credential Manager** only (generic credentials, service `org.tabellarius.desktop`, user `account/<id>/password` or `account/<id>/refresh-token`; long secrets are split into `…#1`, `…#2` chunks because blobs are capped at 2,560 bytes). Never in files or logs; the input's `Debug` redacts the password. Access tokens stay in memory. |
| Local store (encrypted) | `mail-cache.sqlite3` in the app's local data folder (`%LOCALAPPDATA%\org.tabellarius.desktop`), a SQLCipher database (AES-256, WAL): the account settings without secrets (table `accounts`: id, label, address, display name, orb color, servers/ports/security/user name, or the Microsoft scopes granted, plus, for an account connected to Windows, the broker's account id `<authority>|<WAM account id>`, not a secret), folder sync state (UIDVALIDITY, HIGHESTMODSEQ, Graph delta links), headers, flags, previews, the detector's result (JSON) and raw messages up to 4 MiB each, 512 MiB in total (oldest bodies dropped; results and headers stay). Local drafts and the trusted senders (`trusted_senders (account_id, address, added_at)`: normalized address, per account) live here too. The schema is versioned with SQLite `user_version` (`SCHEMA_VERSION` in `cache.rs`): version 2 is the encrypted store (`accounts`, `trusted_senders`, `meta`); version 1, the unencrypted cache, is deleted rather than migrated, so its per-message "trusted" marks do not carry over (the senders must be trusted again). `meta.inspector` versions the stored detector results: raising `INSPECTOR_VERSION` drops the results an older detector got wrong once, so they are inspected again. Row ids (the UI's message ids) are never reused. Any future personal data kept on this PC (signatures, …) belongs in this store, never in plain files. |
| Store key | `cache.key` next to it: the store's random 256-bit key, **wrapped with Windows DPAPI** (`CryptProtectData`, current-user scope, fixed application entropy, no UI; `apps/desktop/src-tauri/src/dpapi.rs`, behind the engine's `KeyProtector` port in `crates/tabellarius-mail/src/at_rest.rs`, injected through `EngineConfig::key_protector`). The raw key is never written to disk and is wiped from memory when dropped. |
| Not personal | `settings.json` (usage-statistics choice) and `install_id` (random), in the same folder, stay plain. |

Removing an account deletes its secrets, its cached rows, its trusted senders and its settings on this PC; nothing on the server.

At rest: the local store (mail and account settings) is **encrypted with SQLCipher (AES-256 with an HMAC-SHA512 per page; the database header and the WAL included; temporary tables stay in memory)**, keyed with a random 256-bit raw key (no passphrase, no key derivation) that is stored only wrapped with DPAPI for the signed-in Windows user. Consequences:

- **Copying the folder is useless**: on another PC or under another Windows user (or after the key file is damaged), DPAPI cannot unwrap the key, so the store cannot be read. The app then logs it (`tracing` info, no secrets), creates a new key, deletes the old store and its `-wal`/`-shm` files (overwritten first, best effort) and starts with an empty store; the next sync downloads the mail again (no folder state is left). Account settings are lost in that case, so accounts must be added again (their Credential Manager entries do not travel either).
- **It does not stop software running as the same Windows user** while that user is signed in: such software can ask DPAPI to unwrap the key, exactly as Tabellarius does (the fixed entropy only stops a plain call that does not know it). That is the same boundary as the Credential Manager. A password reset of a local account by an administrator also loses the DPAPI master key, and with it the store (rebuilt as above).
- **Full-disk encryption (BitLocker / Device Encryption) is still recommended**: it protects the DPAPI master keys, the Credential Manager and everything else when the device is lost, and the blocks of files deleted before this version.
- **Upgrade from the unencrypted cache**: on the first run of this version, an unencrypted `mail-cache.sqlite3` (recognized by its plain SQLite header) is deleted the same way and rebuilt by a full sync, and a plain `accounts.json` from earlier versions is imported into the encrypted store and then overwritten and deleted (an unreadable `accounts.json` stops the engine and is kept, as before: accounts are never dropped silently). Earlier versions cannot open the encrypted store (no downgrade).
- The engine refuses to open the store when the SQLite library was built without SQLCipher (`pragma cipher_version` empty), so a build mistake cannot silently write plain text.

SQLite also runs with `secure_delete=ON` (deleted rows are overwritten), and removing an account also checkpoints the WAL (`TRUNCATE`) and `VACUUM`s the file so its data does not linger in free pages. Secrets in memory (IMAP passwords, OAuth access and refresh tokens, the password typed in the add-account form, the store key) are held in `zeroize::Zeroizing` buffers, wiped when dropped.

Build: `rusqlite` with `bundled-sqlcipher-vendored-openssl` (SQLCipher amalgamation + OpenSSL's libcrypto built from source and linked statically; libsqlite3-sys offers only OpenSSL, system or vendored, or Apple CommonCrypto as SQLCipher's crypto). Building OpenSSL needs a **native Perl**: on Windows, Strawberry Perl (Git for Windows' MSYS Perl cannot configure OpenSSL for MSVC; the CI's Windows job downloads a pinned portable Strawberry Perl and sets `PERL`), on Linux `perl` and `make` (present in the CI's `rust:*-bookworm` image). Without NASM, OpenSSL builds with `no-asm` (portable C AES), fast enough for the store.

### Accounts

- **IMAP + SMTP**: email, password, servers (`tls` = implicit TLS, `starttls` = required STARTTLS, never opportunistic, `none` = only for loopback hosts, i.e. local test servers). Presets (`presets.rs`) for Gmail (app password), Yahoo, iCloud, Fastmail, GMX, Zoho and AOL; no autodiscovery lookup is made (it would send the user's domain to a third party). The login is tested before anything is stored. TLS: rustls with the Mozilla root store (`webpki-roots`).
- **Microsoft** (Outlook.com, Hotmail, Microsoft 365) through Microsoft Graph: OAuth 2.0 authorization code + PKCE S256 in the **system browser**, public client (no secret), authority `https://login.microsoftonline.com/common`, redirect `http://localhost:<random port>/` answered by a one-shot loopback listener (IPv4 and IPv6; requests without our `state` get 404, the state is compared in constant time, each connection must send its request within 2 seconds so a silent local client cannot hold the listener; 5-minute overall timeout; cancellable). Only `https://login.microsoftonline.com/<tenant>/oauth2/v2.0/authorize` URLs are handed to the system browser (parsed and compared exactly). Client id: build-time `TABELLARIUS_GRAPH_CLIENT_ID` (a GUID; without it the option is hidden). Scopes: build-time `TABELLARIUS_GRAPH_SCOPES`, default `offline_access User.Read Mail.Read Calendars.ReadWrite`. Capabilities follow the scopes in the token response: `canModify` needs `Mail.ReadWrite`, `canSend` needs `Mail.Send`; without them actions are refused with `tabMailReadOnly` (nothing is sent to Graph) and the UI says so. Refresh tokens are rotated when Microsoft returns a new one.
- **Microsoft accounts connected to Windows** (like Outlook): through the Windows **Web Account Manager** (WAM, `Windows.Security.Authentication.Web.Core`), behind the engine's `AccountBroker` port (`crates/tabellarius-mail/src/broker.rs`; Windows implementation in `apps/desktop/src-tauri/src/wam.rs`, injected through `EngineConfig::broker`). Provider `https://login.microsoft.com` with authority `organizations` (work or school accounts from *Settings › Accounts › Access work or school* / *Email & accounts*) or `consumers` (personal accounts, including the Windows sign-in account).
  - Listing: `FindAllAccountsAsync(provider, client id)`. Work/school accounts are returned; personal accounts are not listable by apps (`NotAllowedByProvider`), so the UI offers *Use a personal account connected to Windows*, which opens the Windows account dialog for `consumers`. Any other status (`ProviderError`, `NotSupportedByProvider`) gives an empty list.
  - Adding (`add_windows_account`, user action only): a silent request (`GetTokenSilentlyAsync` with the account) first, so a connected account is added without any dialog; if Windows needs the user (consent, password, MFA, expired session), the Windows dialog owned by the main window (`IWebAuthenticationCoreManagerInterop::RequestTokenWithWebAccountForWindowAsync` / `RequestTokenForWindowAsync`, started on the main thread; the only `unsafe` code of `wam.rs`, isolated in `mod native`). Request properties follow MSAL's WAM path: `wam_compat=2.0` for `organizations` (v2 scopes; the response carries `TokenExpiresOn` and `wamcompat_scopes`), `api-version=2.0` + `oauth2_batch=1` for `consumers` (the token is then `access_token=…&scope=…&expires_in=…`). Scopes are the same as the browser flow (`TABELLARIUS_GRAPH_SCOPES`). The address comes from Graph `/me`, as in the browser flow; adding an address that already exists updates that account (switching it between browser and Windows sign-in drops the old refresh token).
  - **Browser fallback**: when WAM fails for any reason other than the user's explicit cancel (`WebTokenRequestStatus::UserCancel`, the only status mapped to `tabMailSignInCancelled`; see `broker::is_user_cancel`), the sign-in continues in the browser PKCE flow, with `login_hint=<address>` when the address is known (listed account or an account already added; then no `prompt=select_account`). The engine emits `mail://sign-in-fallback` and the UI shows "Windows couldn't sign in this account; continuing in your browser." while it waits for the browser (cancellable like any browser sign-in). Personal accounts go to the browser as soon as the silent request fails, without the Windows dialog; work or school accounts try the Windows dialog first. An account added through the fallback becomes a browser account (refresh token in the Credential Manager, no broker id). An account Windows does not list is treated as personal (Windows lists only work or school accounts to apps).
  - Stored: only `broker_account_id` in the account settings (encrypted local store). **Nothing goes to the Credential Manager**; access tokens stay in memory.
  - Background sync asks only silently. When that fails the account is marked `signInRequired` ("Sign in to this Microsoft account again") and no dialog is shown; the user signs in again from *Add account › Microsoft*, choosing the same account.
  - Capabilities follow the granted scopes (from the response; the requested ones when WAM does not report them).
  - Packaging: verified on Windows 11 with the **unpackaged** exe: provider discovery, listing of work/school accounts and silent token requests reach Microsoft Entra (with a placeholder client id, Entra rejects the application with `AADSTS9002331`, so the requests are real). Package identity is not required; the MSIX build runs the same code (not yet tried packaged); personal accounts are not listed in either case. Without a client id, or on other platforms, there is no broker and only the browser option is shown.

**Entra app registration** (Mobile and desktop platform, public client flows allowed): redirect URIs **`http://localhost`** (browser sign-in) and **`ms-appx-web://microsoft.aad.brokerplugin/<client id>`** (Windows accounts through WAM; `<client id>` = `TABELLARIUS_GRAPH_CLIENT_ID`). *Supported account types*: accounts in any organizational directory and personal Microsoft accounts (the `common` audience used by both flows). Delegated `User.Read`, `offline_access`, `Mail.Read`, `Calendars.ReadWrite` today. Add **`Mail.ReadWrite`** (mark read/unread, flag, move, delete) and **`Mail.Send`** (send), then list them in `TABELLARIUS_GRAPH_SCOPES`. `Mail.Read.Shared` is not used.

### Sync

- **IMAP** (`async-imap` + `tokio-rustls`): folders by SPECIAL-USE (`\Sent`, `\Drafts`, `\Archive`, `\Junk`, `\Trash`; `\All` as Archive when there is none), then by common names. Per folder: SELECT (CONDSTORE when offered); a UIDVALIDITY change drops the folder's cache and refetches it; expunged = local UIDs the server no longer lists (`UID SEARCH ALL`); new messages are fetched as `UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER]` in chunks of 200, newest first, at most 5,000 (inbox) / 2,000 (other folders) on the first sync; flag changes with `CHANGEDSINCE` when CONDSTORE is available. One reusable command connection per account; a separate connection IDLEs on INBOX (re-issued every 25 minutes); servers without IDLE are polled every 3 minutes. Errors back off up to 15 minutes.
- **Microsoft Graph**: well-known folders (`inbox`, `sentitems`, `drafts`, `archive`, `junkemail`, `deleteditems`); per-folder `messages/delta` (the first round is limited to the last 180 days; at most 50 pages per sync, continued next time); `@removed` deletes rows; polled every 3 minutes. `nextLink`/`deltaLink` must stay on the Graph host.
- **Scanning stage**: after the headers, the 40 newest unscanned inbox messages are fetched (`BODY.PEEK[]`, which never marks them read, or Graph `$value` MIME) and run through the detector, so the SUSPICIOUS badges are there before anything is opened. Other messages are scanned when opened. IMAP and Graph share the pipeline.
- **Offline**: the UI reads the cache; without network the lists and already-fetched bodies still show, actions fail with a toast and are reverted, and the next sync catches up.

### Actions (user-initiated only)

Mark read/unread (`\Seen` / `isRead`), flag (`\Flagged` / `flag`), move (UID MOVE, else COPY + `\Deleted` + UID EXPUNGE; Graph `move`, whose new id is kept), delete = move to Trash, delete from Trash = permanent (`\Deleted` + expunge / Graph DELETE). A moved message keeps its UI id: the row waits for its new UID and is matched by Message-ID on the next sync. Sending: plain text built with `lettre`, SMTP over rustls with the account's credentials, a copy appended to Sent unless the provider files it itself (Gmail, Yahoo, iCloud, AOL); Graph `sendMail` (`saveToSentItems`). Drafts are kept locally. Attachments are saved only to the user's Downloads folder under a sanitized, non-clashing name, with a Mark of the Web (`Zone.Identifier` stream, `ZoneId=3`, no referrer or host URL) so SmartScreen and Office Protected View treat them as downloaded from the Internet; risky ones are refused by the engine as well as the UI. Remote images are never fetched. The assistant integration stays read-only.

### Calendar

Microsoft accounts only (CalDAV later, same port): `calendars` + `calendarView` (instances expanded, times in UTC via `Prefer: outlook.timezone="UTC"`), mapped to the UI's `CalendarEvent` as concrete, non-recurring events with ids `<accountId>|<graph id>`. Create (RRULE → `patternedRecurrence`), update, move, delete and invitation replies (`accept`/`tentativelyAccept`/`decline`, found by `iCalUId`) use `Calendars.ReadWrite`.

### Diagnostic log

`logs/tabellarius.log` in the app's local data folder (`%LOCALAPPDATA%\org.tabellarius.desktop\logs`; inside the package's private storage for the MSIX build), written by `apps/desktop/src-tauri/src/diagnostics.rs`. Size-capped: at 1 MiB it moves to `tabellarius.log.1` (replacing the previous one), so it never exceeds about 2 MiB. It stays on the PC and is never sent. It records only `info` events of the desktop app (`tabellarius_desktop`) and of the engine's coordinator (`tabellarius_mail::engine`): status and error codes, never tokens, passwords, addresses, account ids, server names or mail content. Lower-level modules whose messages can carry server answers or paths are not recorded. A WAM failure is one line, e.g. `WAM interactive request failed: provider https://login.microsoft.com authority consumers, WebTokenRequestStatus ProviderError (5), ProviderError 0x80048820`.

### Troubleshooting

- **Windows dialog "Something went wrong" with error `0x80048820`** when adding a personal Microsoft account (Outlook.com, Hotmail) through *Use … connected to Windows*: the error comes from the Windows account broker for that personal account, before Tabellarius gets a token. Tabellarius continues in the browser automatically (see "Browser fallback" above), so close the Windows dialog and finish signing in in the browser. That account then works as a browser account. To make Windows sign-in work again for that account, check *Settings › Accounts › Email & accounts* (sign the account out and in again) and that the Microsoft account sign-in service (`wlidsvc`) is not disabled. The diagnostic log shows the status and the `ProviderError` code of each failed WAM request.
- **Account shows "SIGN IN AGAIN"** (Windows account): Windows needs the user (password changed, MFA, consent). Choose the same account under *Add account › Microsoft*.

### Tauri commands and events (`apps/desktop/src-tauri/src/mail.rs`)

Errors: `{ code: "tabMail…", message }` (stable codes in `crates/tabellarius-mail/src/error.rs`; messages never contain secrets or raw server answers).

| Command | Result |
|---|---|
| `mail_capabilities()` | `{ microsoftAvailable, windowsAccountsAvailable, presets: [{ id, label, domains, imap, smtp, note }] }`; server = `{ host, port, security: "tls" / "starttls" / "none" }` |
| `mail_accounts()` | `[{ id, label, email, kind, color, provider: "imap" / "microsoft", canModify, canSend, status: "connected" / "error" / "signInRequired", statusMessage }]` |
| `mail_add_imap_account({ input: { email, displayName, label, username, password, imap, smtp or null, presetId } })` | account (after a successful login) |
| `mail_add_microsoft_account()`, `mail_cancel_sign_in()` | browser sign-in: account; nothing |
| `mail_add_microsoft_account({ windowsAccountId })`, `mail_add_microsoft_account({ windowsPicker: true })` | account connected to Windows (silent, else the Windows dialog); the Windows dialog for a personal account |
| `mail_windows_accounts()` | `[{ id, email, displayName, kind: "personal" / "workOrSchool" }]` (empty when unavailable or not allowed) |
| `mail_remove_account({ accountId })` | nothing |
| `mail_sync()` | `{ added }`; emits `mail://sync-progress` with `[{ accountId, fraction, stage: connecting / headers / scanning / done, fetched, total }]` |
| `mail_messages()` | `[{ id, accountId, folder, date, from: { name, email }, to, cc, subject, preview, bodyLoaded, unread, flagged, verified, attachments: [{ index, name, size, contentType, blockedReason }], images: [{ source }], security, invite, trustedSender, draftText }]`; `security` already has the user's trusted senders applied (see "Security findings") |
| `mail_message_body({ id })` | `{ body, security, attachments, images, invite, verified, trustedSender }` |
| `mail_mark_read({ ids, read })`, `mail_set_flag({ id, flagged })`, `mail_move({ ids, target })`, `mail_delete_permanently({ ids })` | nothing |
| `mail_trust_sender({ accountId, address })`, `mail_untrust_sender({ accountId, address })` | nothing; trust (or stop trusting) every message, existing and future, of the account from exactly that address (normalized; `tabMailInvalidInput` when it is not a single address, `tabMailNotFound` for an unknown account); emits `mail://changed` |
| `mail_trusted_senders()` | `[{ accountId, address, addedAt }]` (normalized address, RFC 3339 date) |
| `mail_save_draft({ draft })`, `mail_discard_draft({ id })`, `mail_send({ draft })` | the draft; nothing; the Sent copy |
| `mail_save_attachment({ id, index })` | `{ fileName }` (saved in Downloads) |
| `calendar_load({ from, to })` | `{ calendars, events }` |
| `calendar_create({ calendarId, draft })`, `calendar_update({ uid, draft })`, `calendar_move({ uid, start, end, tzid?, calendarId? })` | the event |
| `calendar_delete({ uid })`, `calendar_respond({ accountId, icalUid, response })` | nothing |

Events: `mail://changed` (reload messages and accounts), `calendar://changed`, `mail://sign-in-fallback` (a Windows sign-in continues in the browser).

### Tests

`cargo test -p tabellarius-mail`: unit tests; a scripted in-memory IMAP server and a minimal SMTP server (`tests/support`, loopback only) driving the whole engine (trusted senders in `tests/engine_trust.rs`: existing and future messages from the exact address, case/whitespace insensitive, never a display name or a look-alike domain, failed authentication from the trusted server stays suspicious, old results rescanned, risky attachments still blocked, removal clears the list; add, sync, scan, read, mark read, flag, move, delete, permanent delete, UIDVALIDITY reset, send with Sent-copy adoption, attachments, remove); a mocked identity platform + Graph (axum) for the Microsoft flow (PKCE sign-in through the loopback redirect, delta rounds, read-only refusals, token refresh and rotation, calendar); a fake account broker with the same mocked Graph (`tests/engine_broker.rs`: listing, silent add, Windows dialog only on user action or for a personal account, token reuse, silent failure → `signInRequired` without UI, nothing in the credential store, removal; browser fallback: personal-account failure → browser with `login_hint` and no Windows dialog, failing personal-account dialog → browser without hint, cancel → no fallback, work/school failure → Windows dialog then browser). Desktop: `wam.rs` unit tests (account ids, expiry, form-encoded tokens, status mapping) and an ignored live check against this computer's WAM (`cargo test -p tabellarius-desktop wam_on_this_computer -- --ignored --nocapture`, prints counts and codes only). Opt-in: `TABELLARIUS_TEST_GREENMAIL=1` (`tests/greenmail.rs`, a real IMAP/SMTP server in Docker) and `TABELLARIUS_TEST_CREDENTIAL_MANAGER=1` (real Windows Credential Manager round trip, cleaned up afterwards). `cargo test -p tabellarius-mail-security`: the detector, including the reference implementation's cases.
