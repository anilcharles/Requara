# The Requara server, in Rust

The server that the image runs from 1.0.0 (#788): the rewrite of the Go server in `server/api`
(#668). It answers every route of the Go server. The Go server stays in the repository, and is
published once more as `1.0.0-go`, until #790 removes it. Until then a change to a route or to the
request runner goes into both, and the parity harness compares them.

## How it matches the Go server

- **Location**: this crate, `server/api/rust/`, with its own `Cargo.toml`, inside the Go module `server/api`.
- **Migrations**: the Rust server runs the same SQL files as the Go server
  (`server/api/internal/db/migrations`, embedded by `build.rs`), records them in the goose
  version table (`goose_db_version`) the same way, and reads the version the Go server wrote.
  The runner follows goose v3.30.2: its SQL parser (annotations matched without regard to case,
  unknown ones refused, `StatementBegin`/`StatementEnd`, `NO TRANSACTION`), its version table,
  and its refusal to go on when an older migration is missing. `-- +goose ENVSUB ON` is refused
  (no migration uses it). Existing installs upgrade with no extra step. No new migration without an approved schema change.
- **Backup before migrating**: as `internal/db/backup.go`. An older schema is backed up first;
  a failed backup stops start-up before any migration. Methods: `file` (pg_dump, with the same
  file names and pruning), `database` (CREATE DATABASE … TEMPLATE), `s3` (pg_dump streamed to
  a bucket in 16 MB parts, `src/backup_s3.rs`), `sftp` (pg_dump streamed to an SSH host whose
  key is in `known_hosts`, `src/backup_sftp.rs`), `off`.
- **Route list**: generated from the Go router. `go run ./cmd/requara-routes` (in `server/api`)
  walks the real chi router and writes `rust/parity/routes.json`. CI runs it with `-check`.
- **Parity harness**: `dev/scripts/route_diff.py` sends each claimed route to both servers and
  compares status, headers that matter, Set-Cookie names and body (IDs and timestamps normalised).
  Unclaimed routes are reported as `missing`.
- **Strangler proxy (dev only)**: `dev/scripts/strangler_proxy.py` matches each request to its
  pattern in `parity/routes.json` the way chi does (fixed segment before `{param}` before `*`) and
  sends it to Rust when `parity/claims.json` lists that method and pattern; everything else goes
  to Go. Claims are route patterns, e.g. `{"method": "GET", "path": "/api/requests/{id}"}`.
  A GET or HEAD that no API route matches is the web UI: it goes to Rust when
  `parity/static_paths.json` has `"claimed": true`.
- **Web UI**: with `REQUARA_STATIC_DIR` set, every path no route answers is the built web app
  (`server/web/dist`), with the same status, content types, cache headers, redirects, 304s and
  single byte ranges (206, 416) as the Go server. Paths on the route list are never the app shell.
  Not done: several ranges in one request get the whole file (Go answers multipart).
- **requara-cli**: `cli/`, a crate of its own in this workspace, so it doesn't carry the server.
  `cli/tests/recorded.rs` compares everything it prints, writes and sends with a recording of the
  Go one it replaced, the 21 MCP tools included.
- **requara-agent**: `agent/`, which sends My workspace's requests from the person's computer. It
  uses the engine's network client, so a request goes out as the server sends it.
- **Browser engine**: `browser/`, except the OpenAPI lint and change list, which need the same Go libraries as spec-tools (`cmd/spec-wasm`).

## Layout

| Path | What |
|---|---|
| `engine/` | What Requara does with requests, scripts and OpenAPI documents, with no database and no server: `core/`, `runner/`, `sandbox/` and `spec/`. Feature `net` is the network client, `native` (the default) adds the script sandbox under wasmtime and spec-tools |
| `serve/` | The accept loop with Go's limits on slow clients, for the server and requara-agent |
| `cli/`, `agent/` | requara-cli and requara-agent |
| `src/config.rs` | Settings from the environment (the Go names and defaults) |
| `src/config_providers.rs` | Sign-in providers and their settings (internal/config/providers.go, product.go) |
| `src/auth/` | Claims, GitHub and OpenID Connect sign-in as libraries (internal/auth) |
| `src/bao.rs` | OpenBao: AppRole login, KV v2 read, credential lookup as in `baocreds.go` |
| `src/migrate.rs` | goose-compatible migration runner |
| `src/backup.rs` | Backup before an older schema is migrated |
| `src/db.rs` | Start-up: backup, pool, migrations |
| `engine/src/spec/` | OpenAPI parsing, operations, request fields, examples and code samples (#802). Lint and change detection call the Go sidecar (`sidecar.rs`, env `REQUARA_SPEC_TOOLS`) |
| `fixtures/spec/` | Inputs and Go outputs the spec port is checked against (written by `internal/spec/export_fixtures_test.go`) |
| `src/app.rs` | Router: `/healthz`, the route groups, the Go-style 404, and the web UI fallback |
| `src/static_files.rs` | The web UI from `REQUARA_STATIC_DIR`, answered as the Go server answers it |
| `build.rs` | Embeds `../internal/db/migrations/*.sql` |
| `parity/routes.json` | Generated route list (do not edit by hand) |
| `parity/claims.json` | Routes the Rust server answers (all of them) |
| `parity/static_paths.json` | Web UI paths both servers are compared on; `claimed` tells the proxy Rust serves the UI |
| `examples/start_db.rs` | Runs the start-up against one database, without OpenBao (for checking a copy) |
| `src/http/probe.rs` | Test-only routes (GET /api/me, POST /api/environments, PATCH /api/collections/{id}) that run the shared identify, workspace and audit plumbing; not mounted by the server (#921) |
| `examples/probe_server.rs` | The Rust server plus those routes; `dev/scripts/e2e_rust_auth.py` runs it behind the strangler proxy to check Go sessions, API keys and audit rows |
| `tests/` | Route claims; database start-up against a real Postgres; `probe_auth.rs` checks sessions, keys and audit rows with Go's hashes and texts |

## Build, test, run

From `server/api`:

```sh
go run ./cmd/requara-routes          # regenerate rust/parity/routes.json after a route change
go run ./cmd/requara-routes -check   # what CI runs

cd rust
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p requara-cli            # the CLI and its MCP tools, against the recording
cargo test --workspace               # database tests skip without REQUARA_TEST_DATABASE_URL
REQUARA_TEST_DATABASE_REQUIRED=1 cargo test   # ... and fail instead of skipping, as Go's

# a throwaway Postgres just for the tests, removed afterwards
docker run -d --rm --name requara-rs-testpg -e POSTGRES_PASSWORD=t -p 127.0.0.1:55432:5432 postgres:17
REQUARA_TEST_DATABASE_URL=postgres://postgres:t@127.0.0.1:55432/postgres cargo test
docker stop requara-rs-testpg
```

`dev/scripts/e2e_runner_parity.py` sends about 235 saved requests through both servers and
compares what arrived and what each answered. Run it after a change to a request runner (from the
repository root):

```sh
REQUARA_E2E_RUST=both ./dev/scripts/e2e-server.sh
python3 dev/scripts/e2e_runner_parity.py http://localhost:18080 http://127.0.0.1:18090
```

The database tests make their own throwaway databases on that server (`requara_rs_*`) and drop
them. They never touch the database in the URL. The URL's role needs CREATEDB.

Run the server (from `server/api`, the same working directory as the Go server, so the dev
OpenBao credentials in `.dev/` are found):

```sh
cargo run --manifest-path rust/Cargo.toml              # listens on REQUARA_ADDR (:8080 by default)
```

Parity against a running Go server and Rust server:

```sh
python3 dev/scripts/route_diff.py --go http://localhost:8080 --rust http://localhost:8090 --static-dir server/web/dist
python3 dev/scripts/strangler_proxy.py --listen 127.0.0.1:8088 --go http://127.0.0.1:8080 --rust http://127.0.0.1:8090
python3 dev/scripts/strangler_test.py   # unit checks for both scripts
```

The end-to-end scripts through the proxy, so claimed routes are answered by Rust and the rest by
Go (`dev/scripts/e2e-server.sh` starts both servers and the proxy on throwaway data):

```sh
REQUARA_E2E_RUST=proxy ./dev/scripts/e2e-server.sh run
```

Checking a copy of a real database (never run against the database you care about first):

```sh
cargo run --example start_db -- <url of the copy> database   # the backup goes to a second database
```

## Settings

The Rust server reads the same environment variables as the Go server, with the same defaults:
`REQUARA_ENV`, `REQUARA_ADDR`, `REQUARA_FRONTEND_URL`, `REQUARA_PUBLIC_URL`, `REQUARA_ORG_NAME`,
`REQUARA_STATIC_DIR`, `REQUARA_ALLOW_PRIVATE_NETWORK`, `REQUARA_ALLOWED_DOMAINS` (or
`REQUARA_SSO_DOMAINS`), `REQUARA_DEV_DEMO_INVITES`, `REQUARA_AUDIT_RETENTION_DAYS`,
`REQUARA_BACKUP_METHOD`, `REQUARA_BACKUP_DIR`, `REQUARA_BACKUP_KEEP`, `REQUARA_BACKUP_S3_ENDPOINT`,
`_REGION`, `_BUCKET`, `_PREFIX`, `_PATH_STYLE`, `REQUARA_BACKUP_SFTP_HOST`, `_PORT`, `_USER`, `_DIR`,
and the OpenBao settings
`BAO_ADDR`, `BAO_ROLE_ID` / `BAO_ROLE_ID_FILE`, `BAO_SECRET_ID` / `BAO_SECRET_ID_FILE`.

The OpenBao client is set up as the Go client is (`VAULT_` names read too): a 60 s timeout
(`BAO_CLIENT_TIMEOUT`), the system's trusted certificates plus those in `BAO_CACERT`,
`BAO_CACERT_BYTES` and `BAO_CAPATH`, a client certificate (`BAO_CLIENT_CERT` and `BAO_CLIENT_KEY`,
or their `_BYTES` values), `BAO_TLS_SERVER_NAME`, `BAO_SKIP_VERIFY` and `BAO_NAMESPACE`
(`src/bao/tls.rs`). As in Go, `BAO_TLS_SERVER_NAME` is both the TLS server name sent (SNI) and
the name OpenBao's certificate is checked against. Two differences from Go with that setting:
the IPs of the `BAO_ADDR` host are looked up once, at sign-in (Go looks them up for every
connection), so a change of those IPs is followed after a restart; and it doesn't combine with
`HTTPS_PROXY`, because the proxy is asked to connect to the server name, not the `BAO_ADDR` host.
Refused at start-up:
`BAO_SRV_LOOKUP`, `BAO_AGENT_ADDR`, `BAO_PROXY_ADDR`, `BAO_HTTP_PROXY`. Not read (no effect on
whether it connects): `BAO_MAX_RETRIES` (Go retries a failed call twice; Rust doesn't),
`BAO_RATE_LIMIT`, `BAO_WRAP_TTL`, `BAO_MFA`, `BAO_DISABLE_REDIRECTS`.

From OpenBao it reads, under `secret/requara/<env>/` and before it touches the database:
`postgres`, `s3`, `smtp` and `session` (required), `admins`, and the sign-in providers' secret
(`auth`, or `oidc` without `REQUARA_AUTH_PROVIDERS`). The last two may be missing, but a read that
fails stops the start. With `REQUARA_BACKUP_METHOD=s3` it also reads `backup` (`access_key`,
`secret_key`), and with `sftp` too (`private_key`, `known_hosts`).

## Behaviour to know

- The web UI is served from `REQUARA_STATIC_DIR` only when it is set (as in Go).
- River (the job queue): its tables, its migrations (`river/migrations`, run after goose's) and the
  job format are River's own, so either server takes up the other's jobs.
- Listening: `:8080` listens on IPv6 and IPv4, as Go does, with Go's limits on slow clients
  (`serve/`): 10 s for the headers, 10 min for the whole request (a body still arriving
  then is answered 408), 2 min idle between requests. HTTP/1.1 only, as Go without TLS.
- OpenBao tokens are not renewed: the server reads its secrets once at start-up.
- The database setting may be a `postgres://` URL or a libpq `key=value` string, as with Go's pgx.
  The `key=value` form is turned into a URL at start-up; it takes `host` (one host, or a socket
  directory), `port`, `user`, `password`, `dbname`, `sslmode`, `sslrootcert`, `sslcert`, `sslkey`,
  `application_name`, `options` and `hostaddr`. Other keys, and several hosts, are refused.
- Routes follow chi, not axum, for methods: `HEAD` on a GET route is chi's 405 (`Allow: GET`).

## Shared request plumbing (#797)

The route groups import the request plumbing from `src/http/` instead of writing their own:

| Module | Go source | What it gives a group |
|---|---|---|
| `identify.rs` | `server.go` identify, keyAllows | Who is calling (cookie, API key, admin token) |
| `workspace.rs` | `server.go` authenticate | The workspace: X-Workspace, then the saved preference, then the first membership |
| `guards.rs` | adminOnly, sessionOnly, requireEdit, CanEdit | Refusals for the guards |
| `errors.rs`, `body.rs` | httpError, serverError, decodeBody | Error answers and JSON size limits |
| `gojson.rs` | encoding/json's scanner and struct decoding | Go's wording for bad JSON, keys without regard to case, null as no change |
| `params.rs` | urlParam, notFound | Unescaped path ids; "no row" told apart from other errors |
| `audit.rs` | audit.go | The audit writer |
| `mcp.rs` | auditMCP, mcpAction | The audit row for a change made through MCP, or by the chat, that the handler did not write |
| `request_log.rs` | requestLog | One info line per request; streams are skipped |

## Admin, audit, SCIM and instance routes (#785)

| Module | Go source | Routes |
|---|---|---|
| `routes/admin.rs` | `admin.go` | `/api/admin/*` (overview, users, invites, workspaces and their members, directory, settings, history purge, admin tokens) and `GET /api/instance` |
| `routes/audit.rs` | `audit.go` | `GET /api/admin/audit` and `/api/admin/audit.csv` |
| `routes/scim.rs` | `scim.go` | `/scim/v2/*` (users, groups, service provider config, resource types) |
| `routes/gofields.rs` | `encoding/json` | Reads a body as Go fills a struct: keys match without regard to case, a wrong type is worded as Go words it |

The server's own configuration that the console shows (audit retention, SMTP, where the admin list
came from, S3) sits in `AppState.admin` (`AdminInfo`). Go writes a map with its keys sorted; the
handlers do the same (`smap`, `deep_sorted`).

## Ask Requara (#791)

The chat has no Go counterpart, so its routes are in `parity/rust_only.json`, not in `routes.json`.

| Where | What it does |
|---|---|
| `ask/` | The `requara-ask` crate, which the desktop app uses too: the providers (Anthropic through its SDK, OpenAI-compatible services), the conversation, the actions with their previews, and the masking of secrets. It sees a workspace only through its `Workspace` trait |
| `routes/ask.rs` | `/api/admin/ask` (providers, keys, models, on or off), `/api/ask` (what the panel offers; a question, answered as a stream) and `/api/ask/apply` (one previewed change) |

- The chat reads and changes the workspace through this server's own routes, called in process with
  the caller's session, so it has exactly the caller's rights.
- A question never changes anything. A change comes back as a preview with a stamp of what it was
  made from; apply makes it again and refuses (409) when the stamp is no longer the same.
- Everything a provider gets has passed `requara_ask::mask::Masker`. When the workspace's secrets
  can't be read, nothing is sent.
- Provider keys are in OpenBao only (`secret/requara/<env>/ask/<provider>`, one version kept).
- An applied change is audited with `details.client` `chat` (`http/mcp.rs`, `as_chat`).

One route group per module. Each group adds its own module and one line in the router and in
`parity/claims.json`, so the groups do not touch each other's files.
