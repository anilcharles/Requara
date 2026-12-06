# Requara

![Requara's web request page in dark mode: the List users request in the Users API collection, with its query parameters on the left and the JSON response on the right](docs/screenshots/web-dark.png)

![The same request page in light mode](docs/screenshots/web-light.png)

Design, mock and test APIs with your team. Requara ships as two products from this repo:

| Product | What it is | Where it's released |
|---|---|---|
| **Server** | One Go program serving the API and the React web UI. Companies self-host it with Docker. | Docker image [`ghcr.io/anilcharles/requara`](https://github.com/anilcharles/requara/pkgs/container/requara), plus a Docker Compose bundle on each `server-vX.Y.Z` [release](https://github.com/anilcharles/requara/releases) |
| **Desktop** | A native GPUI app. Works on its own as a local API client; signing in to a team's server (Google, GitHub, Microsoft, company SSO, …) adds collaboration. | Installers for macOS, Windows and Linux on each `desktop-vX.Y.Z` [release](https://github.com/anilcharles/requara/releases) |

## Run the server

The server is one Docker image:

```sh
docker pull ghcr.io/anilcharles/requara:0.1.1   # or :latest
```

It needs Postgres, OpenBao (secrets) and S3 storage next to it. The Docker Compose
setup in [`server/deploy/docker-compose.yml`](server/deploy/docker-compose.yml) starts
all of them, wired together. Each server release attaches it as
`requara-selfhost-X.Y.Z.tar.gz`, with the version already pinned:

```sh
tar xzf requara-selfhost-0.1.1.tar.gz && cd requara
cp .env.example .env    # your URL, sign-in providers, admins
docker compose up -d
```

Configuration and sign-in setup: [`server/deploy/README.md`](server/deploy/README.md).
On Kubernetes, use the Helm chart. It's versioned with the server, and by default runs its own
Postgres, OpenBao and S3 storage, like the Compose setup:

```sh
helm install requara oci://ghcr.io/anilcharles/charts/requara --version 0.1.2 \
  --namespace requara --create-namespace \
  --set url=https://requara.your-company.com --set 'admins={you@your-company.com}'
```

Settings: [`server/deploy/helm/requara/values.yaml`](server/deploy/helm/requara/values.yaml).
The chart is published from server 0.1.2 on.

## Layout

```
server/
  api/        Go backend (HTTP API, OIDC sign-in, request runner, mocks, jobs, and the web UI)
  web/        React + TypeScript web UI, built into the server image and served by Go
  deploy/     What customers run: docker-compose.yml, .env.example, OpenBao setup (bring your own OIDC provider)
  version.txt Server version (managed by release-please)
desktop/      GPUI desktop app (Rust)
branding/     Logo SVGs and icongen, which renders every app icon from them
docs/         README screenshots (web-dark, web-light, desktop-dark, desktop-light)
dev/          Local development only: docker-compose for Postgres, Keycloak (local test IdP), S3, Mailpit, scripts
.github/      CI, PR-title check, releases
```

The interface is set in Plus Jakarta Sans, and code (URLs, bodies, JSON) in JetBrains Mono, on the web and in the desktop app.

## Develop

```sh
./dev/scripts/dev-up.sh                        # Postgres, Keycloak, OpenBao (dev mode), S3, Mailpit
(cd server/api && go run ./cmd/requara)         # API on :8080
(cd server/web && npm install && npm run dev)  # web UI on http://localhost:5173
(cd desktop && cargo run)                      # desktop app; works locally, or sign in via http://localhost:5173
```

Sign in as `alex.chen` / `requara-dev`. Stop everything with `./dev/scripts/dev-down.sh`.

The web UI's unit tests (Vitest) run with `cd server/web && npm test`.

### End-to-end tests and the README screenshots

The web UI has a Playwright suite in [`server/web/e2e`](server/web/e2e/README.md). From `server/web`:

```sh
npx playwright install chromium firefox        # once per Playwright version
npm run core && npm run build                  # the engine (Go as WebAssembly) and the UI
npm run e2e                                    # the signed-out app in Chromium and Firefox; no server needed
REQUARA_E2E_URL=http://localhost:8080 npm run e2e:stack   # signed in, against the stack from "Develop"
npm run screenshots                            # retakes docs/screenshots/web-dark.png and web-light.png
```

The two web screenshots at the top of this page are made by `npm run screenshots`, from the same
fixtures the tests use (`server/web/e2e/fixtures`). Retake them with it, never by hand: two runs
give the same files.

### End-to-end scripts

`dev/scripts/e2e_admin.py`, `e2e_parity.py` and `e2e_collections.py` don't run against the dev server above: they sign in through the providers `company`, `corp` and `email`, as CI's Helm job sets them up. Start a server for them with `e2e-server.sh`, on top of `dev-up.sh`:

```sh
./dev/scripts/dev-up.sh              # if it isn't running: Postgres, S3 and Mailpit come from it
./dev/scripts/e2e-server.sh run      # start the server, run the three scripts, stop it
./dev/scripts/e2e-server.sh          # or: start it on http://localhost:18080 and leave it running; it prints the three commands
```

It runs next to the dev server and leaves its data alone: its own database (`requara_e2e_18080` in the dev Postgres, dropped on stop), its own Keycloak on :18081 (the dev realm plus what CI adds) and its own OpenBao on :18200. The sign-in settings are read from `server/deploy/helm/requara/ci/kind-values.yaml`, so CI and the local run can't drift apart. The scripts delete the workspaces and accounts they create, also when they fail part-way.

### Desktop sign-in, end to end

`dev/scripts/e2e_desktop_signin.py` runs the whole sign-in of the desktop app: it starts the installed app, plays the browser (Keycloak's login form, then the redirects to the app's `http://127.0.0.1:<port>/callback`), and checks the app ends up signed in. It also sends the app's listener requests that aren't the callback and expects 404 for them. It needs the signed app with its test hooks, and a running server whose first sign-in option is Keycloak: the dev server from "Develop", or the one from `e2e-server.sh`:

```sh
REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh    # once: builds, signs and installs /Applications/Requara.app
python3 dev/scripts/e2e_desktop_signin.py http://localhost:18080   # the server's address; default http://localhost:8080
```

`--app`, `--user`, `--timeout` and `--screenshot <file>` change the app's path, who signs in, how long each step may take, and keep a picture of the signed-in app. It starts the app only from the signed install and in screenshot mode, where the app leaves the keychain and its saved settings alone, so no password prompt appears and nothing of yours changes. It prints no password, sign-in code or token, and removes its temporary files.

## Releases

[release-please](https://github.com/googleapis/release-please) reads commit messages (the PR title, since PRs are squash-merged) and keeps one release PR open per product:

- `fix: …` → patch, `feat: …` → minor, `feat!: …` → major (0.x: one level lower)
- Changes under `server/` release the server; changes under `desktop/` release the desktop app. Each only when its own files change.
- Merging a release PR tags it (`server-v0.3.0`, `desktop-v0.2.1`) and the release workflow builds and attaches what that product ships.

After the first server release, make the `server` GHCR package public (Package settings → Change visibility) so customers can pull it.

## The desktop app and the server

The desktop app checks `GET /api/version` before signing in. The server reports its `api` level; the app knows which levels it supports (`desktop/src/api.rs`, `SUPPORTED_API`). Raise `APIVersion` in `server/api/internal/api/version.go` only for changes older apps can't handle, and ship a desktop release that supports it first.
