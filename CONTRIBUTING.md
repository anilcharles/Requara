# Contributing to Requara

Contributions are welcome under the [MIT license](LICENSE).

## Layout

```
server/
  api/rust/   The server, in Rust (HTTP API, sign-in, request runner, mocks, jobs, and the web UI),
              requara-cli (api/rust/cli), requara-agent (api/rust/agent) and the browser engine
              (api/rust/browser)
  spec-tools/ The Go helper the server runs for OpenAPI lint, change detection and SAML
  web/        React + TypeScript web UI, built into the server image and served by the server
  deploy/     What customers run: docker-compose.yml, .env.example, OpenBao setup (bring your own OIDC provider)
  version.txt Server version (managed by release-please)
desktop/      GPUI desktop app (Rust)
site/         The website and its docs
action.yml    The GitHub Action that runs a collection; its script and tests are in packaging/action
packaging/    What the action and the desktop packages need
branding/     Logo SVGs and icongen, which renders every app icon from them
docs/         README screenshots (web-dark, web-light, desktop-dark, desktop-light) and checklists
dev/          Local development only: docker-compose for Postgres, Keycloak (local test IdP), S3, Mailpit, scripts
.github/      CI, PR-title check, releases
```

How the server is built: [`server/api/rust/README.md`](server/api/rust/README.md). Up to 1.0.0 there was a Go server too; [how to go back to it from 1.0.0](server/deploy/README.md#going-back-to-the-go-server).

The interface is set in Plus Jakarta Sans, and code (URLs, bodies, JSON) in JetBrains Mono, on the web and in the desktop app.

## Develop

```sh
./dev/scripts/dev-up.sh                        # Postgres, Keycloak, OpenBao, S3, Mailpit
./dev/scripts/server.sh                        # API on :8080, sign-in through ACME ("company") and email
(cd server/web && npm install && npm run dev)  # web UI on http://localhost:5173
(cd desktop && cargo run)                      # desktop app; works locally, or sign in via http://localhost:5173
```

`server.sh` builds the Go helper into `.dev/spec-tools` and runs the server with `cargo run` and the settings of `dev/dev.env`; a setting already in the environment wins. It needs Rust and Go.

The first `npm run dev` also builds the browser engine (`npm run core`, Rust and a little Go to WebAssembly) that My workspace sends through; it is skipped once `server/web/public/core/` has it. Rebuild it with `npm run core` after changing the engine.

Sign in as `alex.chen` / `requara-dev`.
`dev/dev.env` sets `REQUARA_ADMIN_EMAILS=alex@acme.dev`: at start the server makes the admin list match it, so a server started without it against the shared dev database removes every admin. Stop everything with `./dev/scripts/dev-down.sh`.

For recordings there is a second dev realm, "Fieldline Logistics"
(`dev/infra/keycloak/fieldline-realm.json`), with one person: `dana.okafor@fieldline.example`
/ `requara-dev` (a dev password, like acme's). `dev-up.sh` adds it to the dev Keycloak, also
to one that already has data. To offer it next to ACME on the sign-in screen, start the
server with `dev/fieldline.env`:

```sh
./dev/scripts/server.sh dev/fieldline.env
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
REQUARA_ADDR=:8090 REQUARA_PUBLIC_URL=http://localhost:8090 REQUARA_FRONTEND_URL=http://localhost:5174 \
  ./dev/scripts/server.sh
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

### Azure Blob storage tests

`tests/azure_blob_live.rs` runs against [Azurite](https://github.com/Azure/Azurite) or a real account:

```sh
npx azurite-blob --inMemoryPersistence --skipApiVersionCheck &
REQUARA_TEST_AZURE_BLOB_URL=http://127.0.0.1:10000/devstoreaccount1 \
  REQUARA_TEST_AZURE_BLOB_KEY=<Azurite's development key, from its README> \
  cargo test --manifest-path server/api/rust/Cargo.toml --test azure_blob_live
```

Without `REQUARA_TEST_AZURE_BLOB_KEY` it signs in as the server's Azure identity. Azurite takes a
token over HTTPS only (`--oauth basic --cert … --key …`), and `IDENTITY_ENDPOINT` can point at a
stand-in for the managed identity.

### End-to-end tests and the README screenshots

The web UI has a Playwright suite in [`server/web/e2e`](server/web/e2e/README.md). From `server/web`:

```sh
npx playwright install chromium firefox        # once per Playwright version
npm run core && npm run build                  # the browser engine and the UI
npm run e2e                                    # the signed-out app in Chromium and Firefox; no server needed
REQUARA_E2E_URL=http://localhost:8080 npm run e2e:stack   # signed in, against the stack from "Develop"
npm run screenshots                            # retakes docs/screenshots/web-dark.png and web-light.png
```

The two web screenshots at the top of this page are made by `npm run screenshots`, from the same
fixtures the tests use (`server/web/e2e/fixtures`). Retake them with it, never by hand: two runs
give the same files.

### End-to-end scripts

`dev/scripts/e2e_admin.py`, `e2e_parity.py` and `e2e_collections.py` don't run against the dev server above: they sign in through the providers `company`, `corp` and `email`, as the Helm chart's CI values set them up. Start a server for them with `e2e-server.sh`, on top of `dev-up.sh`:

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

## Changing the website

The website and its docs are in `site/`. Before calling a change to them done, go through the
[website checklist](site/CHECKLIST.md).

Some of it is checked on every pull request (`Repository checks`), and a failure blocks the merge:

```sh
(cd site && npm test)                             # links and anchors in and into the website, Compose settings
(cd site && node test/screens.mjs)                # every page on a phone and a desktop (after npm test)
python3 .github/scripts/repo_checks.py origin/main # pictures, video, Markdown links, new links
```

It fails when a picture is below the size its kind needs, a theme or phone crop is missing, the home
page video changes without the README animation, or a link leads nowhere.

## Checklists

- [Testing before a merge](docs/checklists/testing.md)
- [Reviewing a change](docs/checklists/reviewing-a-change.md)
- [Checking a release](docs/checklists/release.md)
- [Testing desktop updates](docs/checklists/desktop-updates.md)
- [Writing style](docs/checklists/writing-style.md)
- [Updating feature pages](docs/checklists/feature-pages.md)
- [Keeping the self-hosting files in sync](docs/checklists/self-hosting-files.md)

## Releases

[release-please](https://github.com/googleapis/release-please) reads commit messages (the PR title, since PRs are squash-merged) and keeps one release PR open per product:

- `fix: …` → patch, `feat: …` → minor, `feat!: …` → major (0.x: one level lower)
- Changes under `server/` release the server; changes under `desktop/` release the desktop app. Each only when its own files change.
- Merging a release PR tags it (`server-v0.3.0`, `desktop-v0.2.1`) and the release workflow builds and attaches what that product ships. Each release is a normal stable version, built from main.

## Rolling back

Releases are stable versions only (there is no beta channel). `rollback-stable.yml` points `latest` back at an earlier stable server version and marks newer stable releases as pre-releases, so the update check and the website offer the rolled-back version. Maintainers run it by hand; it runs in the `production` GitHub environment, so the owner approves each run. Nothing is deleted.

## The desktop app and the server

"Sign in to your organization" opens on the server's sign-in options when the app already knows the server: one it remembered, or one named by a `requara://signin?server=…` link. The first time, the app asks for the server address. Only `http` and `https` addresses are accepted, and a link for a different server than the remembered one asks before the app switches.

The desktop app checks `GET /api/version` before signing in. The server reports its `api` level; the app knows which levels it supports (`desktop/src/api.rs`, `SUPPORTED_API`). Raise `API_VERSION` in `server/api/rust/src/routes/version.rs` only for changes older apps can't handle, and ship a desktop release that supports it first.
