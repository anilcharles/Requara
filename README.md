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
./dev/scripts/dev-up.sh                        # Postgres, Keycloak, OpenBao, S3, Mailpit
(cd server/api && REQUARA_ADMIN_EMAILS=alex@acme.dev go run ./cmd/requara)  # API on :8080
(cd server/web && npm install && npm run dev)  # web UI on http://localhost:5173
(cd desktop && cargo run)                      # desktop app; works locally, or sign in via http://localhost:5173
```

The first `npm run dev` also builds the browser engine (`npm run core`, Go to WebAssembly) that My workspace sends through; it is skipped once `server/web/public/core/` has it. Rebuild it with `npm run core` after changing the Go engine.

Sign in as `alex.chen` / `requara-dev`.
Always start the API with `REQUARA_ADMIN_EMAILS=alex@acme.dev`: at start the server makes the admin list match it, so a server started without it against the shared dev database removes every admin. Stop everything with `./dev/scripts/dev-down.sh`.

For recordings there is a second dev realm, "Fieldline Logistics"
(`dev/infra/keycloak/fieldline-realm.json`), with one person: `dana.okafor@fieldline.example`
/ `requara-dev` (a dev password, like acme's). `dev-up.sh` adds it to the dev Keycloak, also
to one that already has data. To offer it next to ACME on the sign-in screen, start the
server with `dev/fieldline.env`:

```sh
(cd server/api && set -a && . ../../dev/fieldline.env && set +a && go run ./cmd/requara)
```

Dana signs in through "Continue with Fieldline Logistics" and lands in the seeded Fieldline
Logistics workspace: `REQUARA_DEV_DEMO_INVITES` in that file invites her to it as an owner
on every dev start, until she is a member.

The dev OpenBao keeps its data in `.dev/openbao/` (ignored by Git, with its unseal key next to it), and `dev-up.sh` unseals it. So the keys that encrypt each workspace's environment secrets survive a restart of OpenBao or of the Mac; the root token is still `root`. If an OpenBao from before this is still running in memory, the next `dev-up.sh` moves its keys over and restarts it once; restart the API afterwards.

To reset the dev OpenBao: `./dev/scripts/dev-down.sh && rm -rf .dev/openbao`, then `dev-up.sh` again. Secrets already saved in workspaces can't be decrypted after that (sending says "Couldn't decrypt …"): re-enter them in Environments. The same goes for secrets saved before an earlier in-memory restart.

The web UI's unit tests (Vitest) run with `cd server/web && npm test`.

### A second copy on other ports

A second server and web UI (from a git worktree, for example) can run next to the first and
sign in. The dev Keycloak allows the web UI on ports 5173 to 5179; `dev-up.sh` adds them to a
Keycloak that is already running, and keeps its people and data. Pick a free UI port in that
range and any free API port, and tell each side about the other:

```sh
# the server: its own port, and where its UI is (sign-in comes back there)
(cd server/api && REQUARA_ADMIN_EMAILS=alex@acme.dev REQUARA_ADDR=:8090 REQUARA_PUBLIC_URL=http://localhost:8090 \
  REQUARA_FRONTEND_URL=http://localhost:5174 go run ./cmd/requara)
# the web UI: its own port, and where its server is
(cd server/web && REQUARA_WEB_PORT=5174 REQUARA_API_URL=http://localhost:8090 npm run dev)
# the signed-in browser tests (server/web/e2e/README.md), against that UI
(cd server/web && REQUARA_E2E_URL=http://localhost:5174 npm run e2e:stack)
```

- `.dev/` (the server's OpenBao credentials) is made by `dev-up.sh` in the checkout it was run
  from. A server started from a git worktree of that checkout takes the role id from there, and
  logs the file it read. The secret id is never taken from another checkout: each worktree
  needs its own. Run `./dev/scripts/bao-bootstrap.sh` in the worktree (it adds one secret id to
  the shared AppRole and writes it to that worktree's `.dev/`; the existing secret ids and the
  running servers are not touched). Where a worktree can't do that, point the server at files
  with `BAO_SECRET_ID_FILE` (and `BAO_ROLE_ID_FILE`), or set `BAO_SECRET_ID` and `BAO_ROLE_ID`.
- Both copies use the same dev database and the same sign-in session (a browser keeps one
  cookie per host, whatever the port).
- A UI port outside 5173 to 5179: `python3 dev/scripts/keycloak-ports.py http://localhost:6001`
  adds it to the running Keycloak.
- The script-driven end-to-end run has its own throwaway server; `REQUARA_E2E_SERVER_PORT` moves it:
  `REQUARA_E2E_SERVER_PORT=18090 ./dev/scripts/e2e-server.sh run` (its Keycloak and OpenBao:
  `REQUARA_E2E_KEYCLOAK_PORT`, `REQUARA_E2E_BAO_PORT`). Each script also takes the server's
  address: `python3 dev/scripts/e2e_parity.py http://localhost:18090`.
- For the signed-in browser tests against a server that is thrown away afterwards, with a
  worktree's UI or the built UI, use `./dev/scripts/e2e-server.sh ui …` instead of this recipe:
  see "End-to-end scripts" below.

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

The same server can sit behind a web UI, for the signed-in browser tests (`npm run e2e:stack`) or to look at a signed-in UI without touching the dev data. Say which UI:

```sh
# a UI that runs elsewhere, such as the Vite dev server of a git worktree (any free port)
./dev/scripts/e2e-server.sh ui http://localhost:5174
(cd server/web && REQUARA_WEB_PORT=5174 REQUARA_API_URL=http://localhost:18080 npm run dev)
(cd server/web && REQUARA_E2E_URL=http://localhost:5174 npm run e2e:stack)

# or the built UI (server/web/dist), served by the server itself
(cd server/web && npm run core && npm run build)
./dev/scripts/e2e-server.sh ui built
(cd server/web && REQUARA_E2E_URL=http://localhost:18080 npm run e2e:stack)
```

Sign-in comes back to the UI's address: `ui` makes it the server's `REQUARA_FRONTEND_URL` and the redirect its own Keycloak allows, so the port doesn't have to be one of 5173 to 5179. The script prints the commands with its real ports (`REQUARA_E2E_SERVER_PORT` and the others move them). `ui` without an address, or with something that isn't `http://host:port` or `built`, stops and says what it needs. The three Python scripts pass against `ui built`, not against `ui <address>`: they need the server's own address as its frontend URL. `./dev/scripts/e2e-server-test.sh` checks how the script reads its arguments, without starting anything.

The checkout can be anywhere (nothing is mounted into a container). When a start or a script fails, or the server stops on its own, the last line printed says what failed, and the logs are kept in `.dev/e2e-<port>-failed/` until the next start on that port.

### Desktop sign-in, end to end

`dev/scripts/e2e_desktop_signin.py` runs the whole sign-in of the desktop app: it starts the installed app, plays the browser (Keycloak's login form, then the redirects to the app's `http://127.0.0.1:<port>/callback`), and checks the app ends up signed in. It also sends the app's listener requests that aren't the callback and expects 404 for them. It needs the signed app with its test hooks, and a running server whose first sign-in option is Keycloak: the dev server from "Develop", or the one from `e2e-server.sh`:

```sh
REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh    # once: builds, signs and installs /Applications/Requara.app
python3 dev/scripts/e2e_desktop_signin.py http://localhost:18080   # the server's address; default http://localhost:8080
```

`--app`, `--user`, `--timeout` and `--screenshot <file>` change the app's path, who signs in, how long each step may take, and keep a picture of the signed-in app. It starts the app only from the signed install and in screenshot mode, where the app leaves the keychain and its saved settings alone, so no password prompt appears and nothing of yours changes. It prints no password, sign-in code or token, and removes its temporary files.

## Use Requara from Claude Code (MCP)

`requara-cli mcp` lets Claude Code (or any MCP client) read and change your collections, folders, requests and environments, send requests, run collections and read History, through a Requara server.

1. Build the CLI and put it on your `PATH`: `(cd server/api && go build ./cmd/requara-cli)`.
2. In Requara, open Settings › Preferences and turn on **MCP access** (off by default, for each person).
3. Create an API key there, or on the API keys page (`<your server>/settings/keys`, e.g. http://localhost:5173/settings/keys in dev). Its scopes decide what Claude may change.
4. Add the server to Claude Code:

```sh
claude mcp add requara -- requara-cli mcp --server http://localhost:8080 --key rk_…
```

Instead of `--server` and `--key` you can set `REQUARA_URL` and `REQUARA_API_KEY`; `--workspace` (or `REQUARA_WORKSPACE`) picks a workspace other than your current one. Each change is recorded in the audit log as you, marked MCP; secret values never leave the server. More on the website's [Docs page](https://anilcharles.github.io/Requara/docs/mcp/).

## Releases

[release-please](https://github.com/googleapis/release-please) reads commit messages (the PR title, since PRs are squash-merged) and keeps one release PR open per product:

- `fix: …` → patch, `feat: …` → minor, `feat!: …` → major (0.x: one level lower)
- Changes under `server/` release the server; changes under `desktop/` release the desktop app. Each only when its own files change.
- Merging a release PR tags it (`server-v0.3.0`, `desktop-v0.2.1`) and the release workflow builds and attaches what that product ships.

After the first server release, make the `server` GHCR package public (Package settings → Change visibility) so customers can pull it.

## Install the desktop app

Download the installer for your system from the [latest desktop release](https://github.com/anilcharles/requara/releases). The installers aren't signed with a publisher certificate yet, so your system asks you to confirm before the first run. These steps are temporary and go away once signing is in place.

- **macOS** (`.dmg`, Apple silicon or Intel): drag Requara to Applications. Then, in Terminal, run `xattr -dr com.apple.quarantine /Applications/Requara.app` (the app isn't signed with an Apple Developer ID yet), and open Requara from Applications. The `.dmg` has the same note.
- **Windows** (`requara_<version>_x64-setup.exe`): SmartScreen shows "Windows protected your PC". Click **More info**, then **Run anyway**.
- **Linux**: the AppImage (`chmod +x requara_<version>_x86_64.AppImage`, then run it), the `.deb` (`sudo apt install ./requara_<version>_amd64.deb`), or the `.tar.gz` (extract it and run the `requara` binary).

## Beta channel

Betas are early builds of the next version. They can have bugs, so stable stays the default for everyone. A beta is versioned `X.Y.Z-beta.N`.

### How betas are published

Each product has its own release PR from release-please, and a beta is a release PR merged like any other. With `"prerelease": true` and `"versioning": "prerelease"` in `release-please-config.json`, each release PR bumps the beta number (`X.Y.Z-beta.N` to `X.Y.Z-beta.N+1`). Merging it creates a pre-release tag, `server-vX.Y.Z-beta.N` or `desktop-vX.Y.Z-beta.N`, and the release workflow builds it:

- **Server:** the image `ghcr.io/anilcharles/requara:X.Y.Z-beta.N` and the `beta` tag, which always points at the newest beta. `latest` is not touched.
- **Desktop:** the installers for macOS, Windows and Linux on that release.

The beta website is rebuilt when a beta is published.

### Opting in

**Desktop.** Settings › Preferences › Updates, switch on **Beta updates**. It is off by default and takes effect at the next update check. Turning it off never downgrades: a beta copy stays until a newer stable release is out.

Before the first beta installs (the first one after a stable version), the app copies your local data into a backup folder in its data folder, and the install stops if the backup fails. Only one backup is kept. Preferences shows when it was taken and how big it is.

**Server.** Pull the beta by setting the image tag in `.env`, then upgrade:

```sh
# in .env
REQUARA_VERSION=beta

docker compose pull && docker compose up -d
```

`REQUARA_VERSION=latest` (the default) stays on stable. A beta that has to migrate the database backs it up first, as described in [`server/deploy/README.md`](server/deploy/README.md#backups-before-upgrades).

### Going back to stable

**Desktop.** Settings › Preferences › Updates › **Return to stable**. It asks you to confirm, then puts back the data from the backup, turns Beta updates off and restarts the app. Requests, collections, environments and history you added or changed since the backup go back to how they were. Anything already synced to your server stays there. The backup folder can be opened in Finder from the same row. If the backup is missing, the row says so: you can still install the stable version, but your beta data may not open in it.

**Server.** Before a migration, the server backs up the database and logs `database backup taken`, with where the backup is and how to restore it. To go from `beta` back to `latest`:

1. Stop Requara (`docker compose stop`).
2. If the beta migrated the database, restore the backup as described in [`server/deploy/README.md`](server/deploy/README.md#backups-before-upgrades). A stable version can't run against a newer schema.
3. Set `REQUARA_VERSION=latest` in `.env` (or a stable version, such as `0.8.1`), then `docker compose pull && docker compose up -d`.

**Maintainers only.** `promote-stable.yml` turns a beta into the stable release, and `rollback-stable.yml` points `latest` back at an earlier stable version and marks newer stable releases as pre-releases. Both run in the `production` GitHub environment, so the owner approves each run. Nothing is deleted.

## The desktop app and the server

The desktop app checks `GET /api/version` before signing in. The server reports its `api` level; the app knows which levels it supports (`desktop/src/api.rs`, `SUPPORTED_API`). Raise `APIVersion` in `server/api/internal/api/version.go` only for changes older apps can't handle, and ship a desktop release that supports it first.
