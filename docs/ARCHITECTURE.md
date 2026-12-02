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
| `apps/desktop/src-tauri` (`tabellarius-desktop`) | User's Windows PC | Tauri 2 desktop mail client. Scaffold only for now. |
| `FRONT/projects/web` | Browser | Angular website: landing, download page, account panel. Same origin as the API. |
| `FRONT/projects/desktop` | Desktop webview | Angular UI of the desktop app (placeholder shell). |

```
apps/web ──► application ◄── infrastructure-{postgres,memory,oidc}
apps/desktop ──► application        (adapters are chosen only in the apps)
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

`apps/desktop` is a Tauri 2 app whose UI is `FRONT/projects/desktop`: the full "Glass HUD" shell (custom title bar with the Ctrl+K command bar, icon dock with account orbs, folder pills, stacked message cards, reading sheet with the security HUD, compose, sync overlay with the gyroscope loader, assistant panel with confirmation cards, settings, vault lock screen, empty states) running on **mock data**. Mail access (IMAP and Microsoft, read-only, encrypted credential vault, the detector) comes later behind the same ports. The Rust side has one command (`sign_in`, stubbed) and the window permissions of the custom title bar.

### Desktop UI structure (`FRONT/projects/desktop/src/app`)

| Piece | Role |
|---|---|
| `mail/mail-store.ts` — `MailStore` (abstract class, DI token) | Mailbox port: accounts, messages (signals), `move`/`markRead`/`setTrusted`/`saveDraft`/`discardDraft`/`send` (each returns an undo), `sync(onProgress)`. |
| `mail/in-memory-mail-store.ts` | Demo implementation with the prototype's data plus a 4,000-message archive. Replaced by a Tauri-command-backed store over the Rust sync engine. |
| `vault/vault.ts` — `Vault` | Vault port (`state`, `unlock`, `lock`); `InMemoryVault` accepts any non-empty passphrase. |
| `mail/mailbox-view.ts`, `mail/mail-actions.ts`, `mail/sync.service.ts` | UI state (scope, folder, filter, selection, checked), actions with toasts + undo, sync orchestration. |
| `shell/` | `KeyboardService` (app-wide shortcuts), `Appearance` (accent, glow, star drift, density; stored locally; pauses animations while the window is hidden), palette item builder, dock, settings, sync overlay. |
| `mail/message-list.*` | Virtualized list: CDK virtual scroll with a variable-size strategy (group headers 30 px, cards 114/84 px) so thousands of messages render only what is visible. |

Every component is standalone with `OnPush` change detection and signal state. Accessibility follows the prototype: labelled controls, roving tabindex in the list (arrows, Home/End, Delete, X), combobox/listbox palette with `aria-activedescendant`, focus restored after dialogs, `prefers-reduced-motion` disables animation (and the sync runs faster).

### Security findings (UI model)

`mail/security.ts` defines what the detector will produce for each message; the UI only renders it, as text:

```ts
SecurityAssessment = { verdict: 'suspicious' | 'caution', headline, summary, findings: Finding[], hiddenLayers: HiddenLayer[] }
Finding =
  | { kind: 'lookalikeDomain', severity, domain, imitates, substitutions: [{ found, imitates, script }] }
  | { kind: 'linkMismatch',    severity, shownUrl, actualUrl }
  | { kind: 'hiddenText',      severity, technique, wordCount, invisibleCharacters }
  | { kind: 'riskyAttachment', severity, fileName, actualExtension, actualType, disguisedAs }
severity = 'warning' | 'critical'
technique = 'zeroFontSize' | 'whiteOnWhite' | 'zeroWidthCharacters' | 'offscreen'
HiddenLayer = { technique, wordCount?, segments: ({ kind: 'text', text } | { kind: 'invisible', name, codePoint })[] }
```

Message bodies arrive as a sanitized structure (`paragraphs → text | lineBreak | blockedLink`), never HTML. The UI renders everything with text interpolation (no `innerHTML` anywhere for mail content); look-alike characters (Cyrillic, Greek) are highlighted from the text itself. The Rust detector must serialize to this shape (camelCase JSON) when it lands.

### Calendar (`FRONT/projects/desktop/src/app/calendar`)

Tabellarius replaces Outlook, so the desktop app has a calendar next to mail (dock switch Mail / Calendar; Ctrl+K has calendar actions, view switches and event search).

- **Model (RFC 5545):** `CalendarEvent` keeps the iCalendar `UID`, wall-clock `start`/`end` with an IANA `tzid` (TZID; `null` = floating all-day), `rrule` (FREQ DAILY/WEEKLY/MONTHLY/YEARLY, INTERVAL, BYDAY for weekly, COUNT, UNTIL), `exdates` (EXDATE), `overrides` keyed by RECURRENCE-ID (moved occurrences), `sequence`, organizer/attendees with PARTSTAT, reminders (VALARM minutes) and the user's own reply. Calendars belong to accounts, with a color and a visibility toggle.
- **Port:** `CalendarStore` (abstract class) mirrors `MailStore`: signals for calendars and events; `create`/`update`/`delete`/`deleteOccurrence`/`move`/`respond`, each returning an undo. `InMemoryCalendarStore` holds demo data; CalDAV (VEVENT over WebDAV) and Microsoft Graph (`/me/events`, `patternedRecurrence`) adapters replace it later, on the Rust side behind Tauri commands.
- **Time zones:** recurrence is expanded on the event's wall clock in its own zone, then converted to instants with the platform's IANA database (`Intl`), so a 09:00 weekly meeting stays at 09:00 across DST. Nonexistent times (spring forward) use the offset before the gap; ambiguous times (fall back) take the first occurrence (RFC 5545 3.3.5). Views render in the display zone (Settings › Calendar). Expansion is capped at 10,000 candidates and skips ahead for open-ended rules.
- **Views:** day, work week, week (24 h grid, all-day lane, overlap columns, Glass HUD now-line), month (6 × 7), agenda (30 days); mini-month navigator; calendars per account with show/hide. Events move/resize by drag (15-minute snap) or keyboard (Alt+Arrows move by 15 min / 1 day, Alt+Shift+Up/Down resize, Delete removes, Enter opens). Moving one occurrence of a series stores an override. The event sheet edits title, all-day, start/end, time zone, repetition (daily, weekdays, weekly, monthly, yearly; interval; count/until), location, attendees, reminder, calendar and notes, with a conflict hint; recurring events are edited as a series.
- **Invitations:** a message's `text/calendar` part (`Message.invite`) is parsed by `calendar/ics.ts` only when shown: METHOD:REQUEST with exactly one VEVENT; limits 256 KB, 5,000 lines, 8 KB per unfolded line, 200 attendees, 2,000 characters per text field (10,000 for the description), 4 nesting levels; IANA TZIDs, UTC or all-day dates only; control and bidi characters stripped; errors are values, shown as "could not be read safely". The reading sheet shows an RSVP card (Accept / Tentative / Decline) that adds or updates the event in the account's default calendar; an older SEQUENCE never overwrites a newer one; declined events are hidden. **Nothing is added automatically**, and invitations in messages flagged by security show the warning and cannot be answered until the user trusts the sender.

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

### Desktop sign-in (design, not implemented)

The desktop app is an OpenID Connect **public client** (it cannot keep a secret), following RFC 8252 (OAuth 2.0 for Native Apps):

1. The app generates `state`, `nonce` and a PKCE `S256` verifier, binds a loopback listener on `127.0.0.1` with an ephemeral port, and opens the **system browser** (never an embedded webview, so the app never sees the user's password and existing provider sessions are reused) at the authorization endpoint with `redirect_uri=http://127.0.0.1:<port>/callback`.
2. The listener accepts exactly one request on `/callback`, checks `state`, shows a "you can close this tab" page and shuts down (timeout: 5 minutes).
3. The app exchanges the code with the verifier (no client secret) and validates the ID token exactly as the website does (issuer, audience, signature/JWKS, expiry, nonce).
4. Tokens are stored with the OS credential store (Windows Credential Manager via DPAPI), never in plain files. Refresh tokens, if the provider issues them to public clients, are rotated.
5. Sign-out clears the local tokens and opens the provider's `end_session_endpoint` in the system browser.

Provider requirements: a public client registration that allows loopback redirect URIs on any port (RFC 8252 section 7.3) for `http://127.0.0.1/callback`. Fallback when loopback is blocked: a private-use URI scheme redirect (`org.tabellarius.desktop:/callback`) registered by the installer and delivered through the Tauri deep-link plugin.

What exists now: `apps/desktop/src-tauri/src/auth.rs` (`loopback_redirect_uri`, `is_loopback_redirect`, and the `sign_in` command returning `tabSignInUnavailable`).
