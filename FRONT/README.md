# Tabellarius frontend

Angular workspace with two applications that share one lockfile and the design tokens in `shared/styles/`:

- `projects/web` — website: landing page, download page and account panel. Built into `dist/web/browser` and served by the Rust host (`apps/web`) from the same origin as the API (see `docs/ARCHITECTURE.md`).
- `projects/desktop` — UI of the Tauri desktop app (`apps/desktop`), built into `dist/desktop/browser`.

The website keeps neutral styling from shared/styles/tokens.css. The desktop app implements the approved "Glass HUD" design (design/mockups/app-prototype-b.html) with the --hud-* tokens in shared/styles/hud-*.css and the reusable components in shared/ui (import path @tab/ui). Fonts are self-hosted from @fontsource packages.

## Requirements

Node.js 24.15+ (24 LTS) or 26+ (Angular 22).

## Commands

```sh
npm ci                 # install from the lockfile
npm start              # web dev server on :4220; /api, /auth, /health, /downloads proxied to :5200
npm run start:desktop  # desktop UI dev server on :4221 (used by `npm run dev` in apps/desktop)
npm test               # unit tests (Vitest) for both apps
npm run build          # production builds of both apps
```

## Configuration

| Variable | Purpose |
|---|---|
| `PUBLIC_REPOSITORY_URL` | Build time (`npm run build`): "View source" link (https). Defaults to a placeholder. Injected by `scripts/ng-with-env.mjs` as a compile-time constant. |

## Layout (web)

- `src/app/content/site.ts` — product copy and site configuration.
- `src/app/core/` — `SessionService` (`/api/me`, sign-in URL, sign-out), `DownloadsService` (`/downloads/desktop.json`), error code messages (`tab*`, mirrored from the backend).
- `src/app/pages/` — `landing`, `download`, `account` (`/app`), `not-found`.

Sign-in and sign-out are full-page navigations handled by the server (`/auth/login`, `/auth/logout`); HttpClient's built-in XSRF support sends the `XSRF-TOKEN` cookie back as `X-XSRF-TOKEN`.
