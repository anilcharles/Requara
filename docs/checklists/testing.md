# Testing before a merge

Every pull request gets quick checks: formatting, type-check, the web unit tests, the `requara-cli`
and Go helper tests, the website's tests and pages, the Helm chart's rendering, a secret scan and
dependency audits. The server, web browser and desktop tests below also run there when their files
change, and a macOS build for desktop changes. The end-to-end scripts and the signed-in browser
tests run nightly: run them yourself before merging a change they cover.

## Server

1. `cargo test --workspace` in `server/api/rust`, with `REQUARA_TEST_DATABASE_URL` set. Without it
   the database tests skip and still pass. `REQUARA_TEST_DATABASE_REQUIRED=1` makes them fail
   instead. See [the server's README](../../server/api/rust/README.md#build-test-run), which also
   shows how to start a throwaway Postgres.
2. For sign-in, workspaces, collections or anything they reach, run the end-to-end scripts:
   `./dev/scripts/e2e-server.sh run`. See
   [End-to-end scripts](../../CONTRIBUTING.md#end-to-end-scripts).

## Web app

In `server/web`:

1. `npm test`
2. `npm run core && npm run build && npm run e2e`
3. For signed-in screens, `npm run e2e:stack` against a running server
   ([how](../../server/web/e2e/README.md)).

## Desktop app

In `desktop`:

1. `cargo test`
2. `cargo build`, and `cargo build --features screenshot` if you changed code behind that feature.
   Code placed under it compiles only with it.

## Deploy files

- After a change to the Helm chart, render it:
  `helm template requara server/deploy/helm/requara -f server/deploy/helm/requara/ci/kind-values.yaml`
- After a change to `server/deploy`, also follow [Self-hosting files](self-hosting-files.md).
