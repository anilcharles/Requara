# Parity run before the switch to the Rust server (#788)

Run on 2026-12-18 on a development Mac, with development data only. "Rust" is the server in
`server/api/rust`, "Go" the one in `server/api`, or the released image
`ghcr.io/anilcharles/requara:0.3.0` where it says so.

Two builds were used, and each table says which:

- **A**: the server code of https://github.com/anilcharles/Requara/pull/1061, with wasmtime 50.0.4.
- **B**: main at 4537dcb7. The only difference from A in `server/api` is `Cargo.lock`: wasmtime
  50.0.5.

## The same answers (build A)

| Check | Compared | Result |
|---|---|---|
| `route_diff.py`, routes | Go and Rust on one database | 151 match, 0 differ, 0 missing |
| `route_diff.py --static-dir`, the built web UI | the same | 141 match, 0 differ |
| `e2e_mcp_parity.py` | Go, and Rust through the proxy | 35 of 35 match |
| Screenshots of 15 pages in Firefox | Go and Rust on one database | 14 the same to the pixel; `/apis` differs only in "a few seconds ago" and "a minute ago" |

The pages: home, a collection, a request, APIs, environments, history, mocks, monitors, two of the
settings, five of the admin console. None gave a page error or an answer of 400 or above.

## Against Rust alone

| Check | Build | Result |
|---|---|---|
| `e2e-server.sh run` (`e2e_admin.py`, `e2e_parity.py`, `e2e_collections.py`), empty database | B | pass |
| `smoke.py`, empty database, Rust through the proxy | A | pass |
| `e2e_desktop_signin.py`, the signed desktop app | A | pass |
| Browser tests against a signed-in server, Firefox | A | 6 of 7 pass. The seventh looks for a field by its old name ("Add parameter", now "Add variable"); with the new name it passes (https://github.com/anilcharles/Requara/issues/1064) |

## To Rust and back to Go

1. `e2e_server_switch.py`, build B: the Compose bundle on Go 0.3.0, then the Rust image, then Go 0.3.0 again,
   on the same volumes. 121 checks, 0 failed: every answer, the schema, both migration tables, no
   lost rows, and on each server the prune at start, queued mail, a monitor that is due, the
   request log and a clean stop.
2. Build A, on a copy of the development database (107 workspaces, 34 users, 245 requests), with its
   monitors switched off:

   | Check | Rust on the copy | Go on what Rust left |
   |---|---|---|
   | `e2e_parity.py` | pass | pass |
   | `e2e_collections.py` | pass | pass |
   | 12 pages in Firefox | no errors | no errors |
   | goose and River versions | 6 and 8 | 6 and 8 |
   | `smoke.py`, `e2e_admin.py` | stop early | stop at the same steps |

   The last two are written for an empty database: they expect exactly six APIs and one account
   per address, and the copy has more. That is why both servers stop at the same steps.

## Not checked

- Secrets in the copied development database: the copy ran with a new OpenBao, so their values
  could not be read. `e2e_server_switch.py` does cover a secret written by Go and read by Rust.
- The desktop app's sync of collections against Rust. Only its sign-in ran. qa-tester runs this
  before the switch.
- The visual check by visual-checker. The comparison above is of pixels, 15 pages, one window size,
  the dark theme. visual-checker does its own before the switch.
- The steps for an install to go back to Go, as a guide to follow: they come with the switch itself,
  because they name an image that does not exist yet.
- Stopping `e2e-server.sh` in the moment its server starts. Its two fixed clean-up lines were run on
  their own with processes that exit 1 and 143, and the script was stopped for real while running
  and while building; each time nothing was left.
- Helm, and the amd64 image. All of this ran on arm64 with Docker Compose or the plain binary.
- Load, and a run longer than a few minutes.

## To run it again

```sh
REQUARA_E2E_RUST=proxy ./dev/scripts/e2e-server.sh ui built     # Rust on port + 10, Go on port + 11
python3 dev/scripts/route_diff.py --go http://127.0.0.1:18091 --rust http://127.0.0.1:18090 --static-dir server/web/dist
python3 dev/scripts/e2e_mcp_parity.py http://127.0.0.1:18091 http://localhost:18080
REQUARA_E2E_RUST=1 ./dev/scripts/e2e-server.sh run
python3 dev/scripts/e2e_server_switch.py --to requara-rs:dev
REQUARA_E2E_DUMP=<pg_dump archive> REQUARA_E2E_RUST=1 ./dev/scripts/e2e-server.sh ui built
```
