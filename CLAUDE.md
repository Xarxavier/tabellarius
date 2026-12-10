# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

Tabellarius is a free, open-source (MIT) desktop mail client for Windows that replaces Outlook with a security-first design: IMAP/SMTP and Microsoft (Graph) accounts, every message passed through a phishing and hidden-content detector and shown as text only, secrets only in the Windows Credential Manager, and sanitized mail exposed to the Maiordomus assistant (read-only). Sibling project of Maiordomus; same conventions where they apply.

Status: early development — the website (landing, download page, OIDC sign-in) and a working desktop mail client (real IMAP/SMTP and Microsoft accounts through the mail engine in `crates/tabellarius-mail`, detector in `crates/tabellarius-mail-security`, local SQLCipher-encrypted store with a DPAPI-wrapped key, Microsoft calendar). Desktop platform sign-in is still a stub. No pricing or plans anywhere: the product is free. Contracts between website, frontend, desktop app and the identity provider live in `docs/ARCHITECTURE.md`; self-hosting in `infra/README.md`.

## System shape

One Cargo workspace (root `Cargo.toml`) and one Angular workspace (`FRONT/`), two deliverables:

1. **Website** — `apps/web` (`tabellarius-web`): axum + tokio composition root serving `FRONT/projects/web` (static build, same origin), `/auth/**` (OIDC sign-in), `/api/**`, `/health/live`, `/health`. Users sign in through the platform's OpenID Connect provider as a server-side confidential client (code + PKCE S256, state, nonce); Tabellarius stores no passwords.
2. **Desktop app** — `apps/desktop` (`tabellarius-desktop`, Tauri 2) with UI `FRONT/projects/desktop`, distributed through the one-line installer `GET /install.ps1` (portable build in `wwwroot/downloads`, built by the CI's Windows job; see "One-line installer" in docs/ARCHITECTURE.md) and later the Microsoft Store (MSIX). The installer's Defender exclusion covers only the installed `Tabellarius.exe` file, never a folder or the process. Desktop sign-in (public client, system browser + loopback redirect, PKCE) is designed in `docs/ARCHITECTURE.md` and stubbed.

The desktop crate is a workspace member but not a default member: plain `cargo build/test/clippy` covers the server side; use `-p tabellarius-desktop` for the desktop app.

## Architecture conventions

Hexagonal, feature-sliced:

- `crates/tabellarius-application` — entities, ports (async traits) and use cases; depends on no other Tabellarius crate. Use cases: `features/<area>/<use_case>.rs` with `<X>Request`, `<X>Response`, `<X>Handler::execute(&self, request) -> Result<_, AppError>`; ports injected as `Arc<dyn Trait>`. No mediator.
- `crates/tabellarius-infrastructure-<adapter>` — one crate per adapter (`postgres`, `memory`, `oidc`). Adapters are chosen only in the apps' composition roots (`apps/web/src/state.rs`).
- `crates/tabellarius-mock-oidc` — test/dev-only OpenID Connect issuer; never a dependency of a deployable (dev-dependency only).
- `apps/web` — endpoints one file per route under `src/endpoints/<area>/`; config only in `src/config.rs` from environment variables.
- Persistence: plain SQL migrations in `crates/tabellarius-infrastructure-postgres/migrations/`, embedded and applied at startup, **frozen once committed** and **idempotent**. Runtime SQL only (no compile-time DB). `DB_PROVIDER=InMemory` for Development.
- Tenancy: every user-owned table has `user_id`; handlers filter by the authenticated user and never take a user id from the request.
- Errors: stable `tab*` codes (`ErrorCode`), envelope `{ code, message, msn }` with real HTTP statuses; mirrored in `FRONT/projects/web/src/app/core/error-messages.ts`. Never rename a code.
- Time via the injected `Clock` port.
- Frontend: Angular (standalone components, signals, zoneless). Desktop: the approved "Glass HUD" design (design/mockups/app-prototype-b.html is the visual and interaction spec), restyled as translucent panels over an animated background (`shell/backdrop`, cheap by design: reduced-resolution WebGL, animates only briefly after input, paused when the window is inactive) with a sidebar of account/folder tabs joined to the content panel, built from the --hud-* tokens in FRONT/shared/styles/hud-*.css and the components in FRONT/shared/ui (@tab/ui); components use tokens, never raw values. Website: keeps its current neutral tokens (tokens.css) until its own design is approved. Mail content is rendered as text only (no innerHTML).
- Tests: `cargo test` (use cases over the in-memory adapters; HTTP integration tests drive the real router plus the mock issuer over loopback, including the full sign-in flow); real-Postgres tests run only when `TABELLARIUS_TEST_DATABASE_URL` is set. Frontend: `ng test` (Vitest).

## Feature notes

- **Calendar** (desktop, `FRONT/projects/desktop/src/app/calendar`): RFC 5545 model (UID, TZID, RRULE, EXDATE, RECURRENCE-ID overrides), `CalendarStore` port mirroring `MailStore` (Microsoft Graph through the mail engine; CalDAV later; in-memory only in tests). Recurrence expands on the event's wall clock in its zone. Invitations (`Message.invite`, text/calendar) are parsed defensively in `calendar/ics.ts` (size/line/field limits, errors as values) and never auto-added; flagged messages cannot be answered.
- **Usage statistics**: on by default, one switch to turn off (desktop Settings › Privacy & statistics); exactly five fields; endpoint compiled in only with `TABELLARIUS_STATS_URL`. Server: `POST /api/telemetry/events`, admin page `/admin/stats` for `ADMIN_EMAILS`. Contract in docs/ARCHITECTURE.md; disclosure in README "Privacy & statistics" — keep both in sync with any change to what is sent. Switching to opt-in = `DEFAULT_USAGE_STATS = false` (`stats/settings.rs`) + mount `tab-stats-prompt`.
- **Desktop updates** (`apps/desktop/src-tauri/src/update`, banner `shell/update-banner.ts`): checks `desktop.json` (plain GET, no identifiers) 30 s after start and every 6 h; manifest URL compiled in from `TABELLARIUS_UPDATE_URL` or the stats site; never for Store (packaged) installs. With `TABELLARIUS_UPDATE_PUBLIC_KEY` compiled in, the manifest must carry a valid Ed25519 signature (`desktop.json.sig`, written by the CI with the secret `TABELLARIUS_UPDATE_SIGNING_KEY` through `tabellarius-sign` in `crates/tabellarius-update-signing`; never commit a secret key). Self-update only for the `/install.ps1` copy: SHA-256-verified zip staged as `.<tag>.new` siblings, journaled rename-only swap (`update.pending`, exe last), handoff to `--updated <tag>` that must confirm within 45 s or is rolled back, start-up recovery of any interrupted swap; the mail store is single-writer (`store_lock.rs`). Contract in docs/ARCHITECTURE.md "Desktop updates"; disclosed in README and the privacy policy — keep them in sync.
- **New-mail notifications** (`apps/desktop/src-tauri/src/notify`, engine `EngineEvents::new_mail`, UI `shell/mail-notifications.service.ts`): only new unread inbox arrivals of background syncs (no first sync/backfill); sender + subject only for mail the detector cleared, neutral text otherwise, sanitized (bidi/invisible/control stripped); grouped above 3; Do not disturb + per-account switches in `notifications.json`. Contract in docs/ARCHITECTURE.md "New-mail notifications".
- **Privacy policy**: `/privacy` + `/es/privacy` (text in `FRONT/projects/web/src/app/content/privacy.ts`), operator details only from `SITE_OPERATOR_*` via `GET /api/legal/operator`. Must match what the code does; update it (both languages) with any change to collected or kept data.
- **Microsoft Store**: MSIX via `scripts/package-msix.ps1` (manifest template + assets in `apps/desktop/msix`); package identity only from `TABELLARIUS_MSIX_*` env vars, never committed; Store builds unsigned (the Store signs). The desktop app writes only to its local data folder (`app_local_data_dir`), never the install dir.
- **Configuration rule**: production deploys are CI/CD only. Every new environment variable must be optional with a safe production default; `production_starts_with_only_the_server_variables` (apps/web/src/config.rs) boots Production with only the variables the server has.
- **Design prototype**: `design/mockups/app-prototype-b.html` is the visual/interaction spec (mail + calendar); update it alongside UI changes the user should review.

## Security rules

- Mail content will be untrusted input: never render scripts or remote content, never let mail text drive actions.
- Tenant isolation is enforced in the backend.
- Session tokens are stored hashed; cookies HttpOnly + SameSite=Lax (+ Secure and `__Host-` in Production); state-changing endpoints require the `X-XSRF-TOKEN` header.
- Return URLs are same-origin relative paths only (no open redirects).

## Public-repo privacy rules (enforced)

The repository is public. Nothing that identifies a contributor's machine or infrastructure may be committed:

- No absolute user paths (`C:\Users\...`, `/home/...`, `/Users/...`), usernames, hostnames, IPs, emails, phone numbers, tokens or deployment-specific domains in any tracked file — code, tests, fixtures, docs, configs or commit messages. Use `example.com` placeholders.
- Never name or reference other private projects, organizations, providers or deployment targets of contributors. The identity provider is only "an OpenID Connect provider" / "the platform sign-on", configured by environment variables.
- Infrastructure lives only as generic templates (`infra/*.example`); real values stay on the server or in gitignored files. The CI file (`azure-pipelines.yml`) is generic and names no organization agent pool.
- Commit author email must be a no-reply address (the hook enforces it).
- Working notes (`odd/`) and the private term list (`.privacy-denylist`) are gitignored; machine-specific notes go in `CLAUDE.local.md` (gitignored).
- Guards: `git config core.hooksPath .githooks` enables `scripts/privacy-check.sh` on pre-commit and commit-msg; CI runs `scripts/privacy-check.sh --all` plus gitleaks.
- Before every commit, review the staged diff for paths or personal data and report any finding.

## Working conventions

- Code, comments and documentation in English.
- Domain logic test-first.
- Keep README installation and configuration instructions current with every setup change.

## Commands

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings                 # server side (default members)
cargo clippy -p tabellarius-desktop --all-targets -- -D warnings
cargo test                                                # all server-side tests
cargo test -p tabellarius-web --test login_flow           # one integration test file
cargo run -p tabellarius-mock-oidc                        # dev-only issuer on 127.0.0.1:5201
APP_ENVIRONMENT=Development DB_PROVIDER=InMemory WEB_ROOT=FRONT/dist/web/browser \
  OIDC_ISSUER=http://127.0.0.1:5201 OIDC_CLIENT_ID=tabellarius-dev OIDC_CLIENT_SECRET=dev-secret \
  cargo run -p tabellarius-web                            # http://localhost:5200
bash scripts/privacy-check.sh --all                       # privacy audit of the whole tree
```

Frontend (from `FRONT/`, Node 24.15+): `npm ci`, `npm start` (web, port 4220, proxies to 5200), `npm run start:desktop` (4221), `npm test`, `npm run build`.

Desktop (from `apps/desktop/`): `npm ci`, `npm run dev`, `npm run build` (NSIS installer, unsigned).
