#!/usr/bin/env bash
# Starts a local server that the end-to-end scripts pass against, next to the
# normal dev server and without touching its data.
#
#   ./dev/scripts/dev-up.sh              first: Postgres, S3 and Mailpit come from it
#   ./dev/scripts/e2e-server.sh          start the server and wait; Ctrl-C stops it
#   ./dev/scripts/e2e-server.sh run [n]  start it, run e2e_admin.py, e2e_parity.py
#                                        and e2e_collections.py n times (default 1)
#                                        against that one server, then stop it
#   ./dev/scripts/e2e-server.sh ui <address>   start it for a web UI that runs
#                                        somewhere else, e.g. the Vite dev server
#                                        of a git worktree: ui http://localhost:5174
#   ./dev/scripts/e2e-server.sh ui built       start it serving the built web UI
#                                        (server/web/dist) at its own address
#
# "ui" is for the signed-in browser tests (npm run e2e:stack, see
# server/web/e2e/README.md) and for looking at a signed-in UI by hand. Sign-in
# comes back to the UI's address: it is the server's frontend URL and the
# redirect URI in this server's Keycloak, so any free port works (the dev
# Keycloak's 5173 to 5179 don't apply here). With an address, the server does
# not start the UI; the script prints the command that does. The three Python
# scripts need the server's own address as its frontend URL, so they pass
# against "ui built" but not against "ui <address>".
#
# The dev server (go run ./cmd/requara on :8080) can't serve the scripts: they
# sign in through the providers "company", "corp" and "email", and need the
# server's own address as its frontend URL. So this starts a second server on
# :18080 with the settings CI uses, read from
# server/deploy/helm/requara/ci/kind-values.yaml (one place, no copy to drift),
# and everything a run writes to goes in throwaway places:
#
#   database   requara_e2e_<port>, created in the dev Postgres, dropped on stop
#   OpenBao    its own dev-mode instance on :18200 (in memory)
#   Keycloak   its own container on :18081 with CI's realm: the dev realm plus
#              this server's redirect URI and the SAML client (ci/e2e-realm.py)
#   S3         its own bucket requara-e2e-<port> in the dev SeaweedFS, removed on stop
#   mail       the dev Mailpit (the scripts use addresses of their own)
#
# The dev database, the dev Keycloak realm and the dev OpenBao are not changed.
# The checkout can be anywhere: nothing is mounted into a container (Docker
# here is colima, which only shares the home folder), the realm is copied in.
#
# When a start or a script fails, or the server stops on its own, the logs
# (server.log, keycloak.log, bao.log, the failed script's output) are kept in
# .dev/e2e-<port>-failed/ until the next start on that port; everything else
# is removed as usual.
# REQUARA_E2E_DUMP=<file> fills the new database from a pg_dump custom-format
# archive first, to run against a copy of existing data. Its monitors are switched
# off in the copy, and secrets in it can't be read: this server's OpenBao is new.
# Other ports: REQUARA_E2E_SERVER_PORT, REQUARA_E2E_KEYCLOAK_PORT, REQUARA_E2E_BAO_PORT.
# Postgres, S3 and Mailpit somewhere else (CI's own compose project, see
# dev/docker-compose.yml): COMPOSE_PROJECT_NAME and REQUARA_DEV_PG_PORT,
# REQUARA_DEV_S3_PORT, REQUARA_DEV_SMTP_PORT, REQUARA_DEV_MAILPIT_PORT.
set -euo pipefail
cd "$(dirname "$0")/../.."  # repo root

PORT=${REQUARA_E2E_SERVER_PORT:-18080}
KC_PORT=${REQUARA_E2E_KEYCLOAK_PORT:-18081}
BAO_PORT=${REQUARA_E2E_BAO_PORT:-18200}
URL=http://localhost:$PORT
KC=http://localhost:$KC_PORT
DB=requara_e2e_$PORT
BUCKET=requara-e2e-$PORT
KC_NAME=requara-e2e-keycloak-$PORT
STATE=$PWD/.dev/e2e-$PORT
KEPT=$STATE-failed
VALUES=server/deploy/helm/requara/ci/kind-values.yaml
COMPOSE=(docker compose -f dev/docker-compose.yml)
PG_PORT=${REQUARA_DEV_PG_PORT:-5433}
S3_PORT=${REQUARA_DEV_S3_PORT:-9000}
SMTP_PORT=${REQUARA_DEV_SMTP_PORT:-1025}
MAILPIT_PORT=${REQUARA_DEV_MAILPIT_PORT:-8025}

usage() {
  cat >&2 <<EOF
usage: $0                 start the server and wait
       $0 run [times]     start it, run the three end-to-end scripts, stop it
       $0 ui <address>    start it for a web UI at that address, e.g. http://localhost:5174
       $0 ui built        start it serving the built web UI (server/web/dist)
EOF
  exit 2
}
mode=${1:-up}
rounds=1
# Where the browser app lives: the server itself, unless "ui <address>" names
# a UI that runs somewhere else.
FRONTEND=$URL
STATIC=$PWD/server/web/public
case $mode in
  up) [ $# -le 1 ] || usage ;;
  run) rounds=${2:-1} ;;
  ui)
    ui=${2:-}
    ui=${ui%/}
    if [ -z "$ui" ] || [ $# -gt 2 ]; then
      echo "\"ui\" needs to know which web UI: the address of one that runs elsewhere (ui http://localhost:5174, for the Vite dev server of a worktree), or \"built\" for server/web/dist served by this server" >&2
      usage
    elif [ "$ui" = built ]; then
      STATIC=$PWD/server/web/dist
      if [ ! -f "$STATIC/index.html" ]; then
        echo "there is no built web UI in $STATIC: build it first with (cd server/web && npm run core && npm run build)" >&2
        exit 1
      fi
    elif [[ ! $ui =~ ^https?://[A-Za-z0-9.-]+:[0-9]+$ ]]; then
      echo "\"$2\" is not a web UI address: give it as http://host:port with nothing after the port (ui http://localhost:5174), or \"built\"" >&2
      usage
    elif [ "$ui" = "$URL" ]; then
      echo "$ui is this server's own address (REQUARA_E2E_SERVER_PORT): to have the server serve the UI itself, use \"ui built\"" >&2
      exit 2
    else
      FRONTEND=$ui
    fi
    ;;
  *) usage ;;
esac

case ${REQUARA_E2E_RUST:-} in
  "" | 1) extra_ports=() ;;
  both) extra_ports=("$((PORT + 10))") ;;
  proxy) extra_ports=("$((PORT + 10))" "$((PORT + 11))") ;;
  *) echo "REQUARA_E2E_RUST is 1, both or proxy, not \"$REQUARA_E2E_RUST\"" >&2; exit 2 ;;
esac
for port in "$PORT" "$KC_PORT" "$BAO_PORT" ${extra_ports[@]+"${extra_ports[@]}"}; do
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    echo "port $port is in use: is another e2e-server.sh running? (REQUARA_E2E_SERVER_PORT, REQUARA_E2E_KEYCLOAK_PORT and REQUARA_E2E_BAO_PORT pick other ports)" >&2
    exit 1
  fi
done
psql() { "${COMPOSE[@]}" exec -T postgres psql -U requara -d postgres -v ON_ERROR_STOP=1 -q "$@"; }
if ! psql -c 'select 1' >/dev/null 2>&1 || ! curl -sf "http://localhost:$MAILPIT_PORT/api/v1/info" >/dev/null; then
  echo "the dev Postgres and Mailpit aren't running: start them with ./dev/scripts/dev-up.sh" >&2
  exit 1
fi

server_pid= rust_pid= proxy_pid= bao_pid= last_line=
# The logs outlive a failed run: without them a server that stopped on its own
# can't be diagnosed.
keep_logs() {
  mkdir -p "$KEPT"
  docker logs "$KC_NAME" > "$KEPT/keycloak.log" 2>&1 || rm -f "$KEPT/keycloak.log"
  for f in server.log rust.log proxy.log bao.log script.out; do
    [ -f "$STATE/$f" ] && cp "$STATE/$f" "$KEPT/$f"
  done
  [ -n "$(ls -A "$KEPT")" ] || { rmdir "$KEPT"; return 1; }
}
cleanup() {
  local status=$1 kept=
  trap - EXIT INT TERM
  echo "stopping the end-to-end server and removing what it used"
  # wait gives the process's own exit code; without "|| true" anything but 0 would end the clean-up here.
  [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && { wait "$server_pid" 2>/dev/null || true; }
  [ -n "$rust_pid" ] && kill "$rust_pid" 2>/dev/null
  [ -n "$proxy_pid" ] && kill "$proxy_pid" 2>/dev/null && { wait "$proxy_pid" 2>/dev/null || true; }
  [ -n "$bao_pid" ] && kill "$bao_pid" 2>/dev/null
  # 130 is Ctrl-C, the normal way to stop.
  if [ "$status" != 0 ] && [ "$status" != 130 ] && keep_logs; then kept=1; fi
  # Nothing below may end the clean-up early: a start that failed before the
  # server ran has no bucket to delete, for one.
  docker rm -f "$KC_NAME" >/dev/null 2>&1 || true
  psql -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)" || echo "could not drop the database $DB" >&2
  echo "s3.bucket.delete -name $BUCKET" | "${COMPOSE[@]}" exec -T s3 weed shell >/dev/null 2>&1 || true
  rm -rf "$STATE"
  [ -n "$kept" ] && echo "the logs of this run are kept in $KEPT" >&2
  # What went wrong is the last thing printed, below the logs and the clean-up.
  [ -n "$last_line" ] && printf '%s\n' "$last_line" >&2
  return 0
}
# Stops with a message that stays the last thing printed.
die() { last_line=$1; exit 1; }
trap 'status=$?; cleanup "$status"; exit $status' EXIT
trap 'exit 130' INT TERM

rm -rf "$STATE" "$KEPT"
mkdir -p "$STATE/realm"

# --- Keycloak: the dev realm with what this server adds, as in CI ---
image=$(sed -n 's/^ *image: *\(quay\.io\/keycloak\/keycloak:.*\)$/\1/p' dev/docker-compose.yml)
# Sign-in comes back to the frontend URL, so that is the address Keycloak allows.
# This run's client secret: Keycloak's realm and the server get the same one, and it is not written to a file.
CLIENT_SECRET=$(openssl rand -hex 24)
REQUARA_E2E_CLIENT_SECRET=$CLIENT_SECRET python3 server/deploy/helm/requara/ci/e2e-realm.py dev/infra/keycloak/acme-realm.json "$FRONTEND" > "$STATE/realm/acme-realm.json"
docker rm -f "$KC_NAME" >/dev/null 2>&1 || true
# The realm is copied into the container, not mounted: a mount is empty when
# the checkout is in a folder Docker doesn't share (colima: outside the home
# folder), and Keycloak then starts without the realm.
# CI labels its own container, so the sweep in ci.yml finds a dead run's one
# and never a developer's (REQUARA_E2E_CI is set by the CI job only).
ci_label=; [ -n "${REQUARA_E2E_CI:-}" ] && ci_label="--label requara.ci-e2e=1"
docker create $ci_label --name "$KC_NAME" -p "127.0.0.1:$KC_PORT:8080" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD=admin \
  -e KC_HOSTNAME="$KC" \
  "$image" start-dev --import-realm >/dev/null
docker cp "$STATE/realm/." "$KC_NAME:/opt/keycloak/data/import" >/dev/null
docker start "$KC_NAME" >/dev/null

# --- OpenBao: only what the server reads ---
export BAO_ADDR=http://127.0.0.1:$BAO_PORT BAO_TOKEN=root
bao server -dev -dev-no-store-token -dev-root-token-id=root -dev-listen-address="127.0.0.1:$BAO_PORT" > "$STATE/bao.log" 2>&1 &
bao_pid=$!
printf "waiting for OpenBao"; until curl -sf "$BAO_ADDR/v1/sys/health" >/dev/null; do printf .; sleep 1; done; echo
bao kv put -mount=secret requara/dev/postgres url="postgres://requara:requara@localhost:$PG_PORT/$DB?sslmode=disable" >/dev/null
bao kv put -mount=secret requara/dev/s3 endpoint="localhost:$S3_PORT" access_key="requara" secret_key="requara-dev-s3" bucket="$BUCKET" >/dev/null
bao kv put -mount=secret requara/dev/smtp addr="localhost:$SMTP_PORT" from="Requara <no-reply@requara.local>" >/dev/null
bao kv put -mount=secret requara/dev/session hash_key="$(openssl rand -hex 32)" >/dev/null
bao secrets enable transit >/dev/null
bao policy write requara-backend dev/infra/openbao/policies/requara-backend.hcl >/dev/null
bao auth enable approle >/dev/null
bao write auth/approle/role/requara-backend token_policies=requara-backend token_ttl=1h token_max_ttl=24h secret_id_ttl=0 >/dev/null
BAO_ROLE_ID=$(bao read -field=role_id auth/approle/role/requara-backend/role-id)
BAO_SECRET_ID=$(bao write -f -field=secret_id auth/approle/role/requara-backend/secret-id)
export BAO_ROLE_ID BAO_SECRET_ID

# --- the database ---
psql -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)" -c "CREATE DATABASE \"$DB\""
if [ -n "${REQUARA_E2E_DUMP:-}" ]; then
  "${COMPOSE[@]}" exec -T postgres pg_restore -U requara -d "$DB" --no-owner --exit-on-error < "$REQUARA_E2E_DUMP"
  # The copy must not send the requests the original sends on a schedule.
  "${COMPOSE[@]}" exec -T postgres psql -U requara -d "$DB" -v ON_ERROR_STOP=1 -qc "UPDATE monitors SET enabled = false"
  echo "Database           $DB, filled from $REQUARA_E2E_DUMP"
fi

# --- the server, with CI's sign-in settings ---
# kind-values.yaml is the one place they are written down: its providers, its
# REQUARA_* values and its admins, with Keycloak's address inside the cluster
# replaced by this one's.
settings=$(python3 - "$VALUES" "$KC" <<'EOF'
import re, shlex, sys
text, keycloak = open(sys.argv[1]).read(), sys.argv[2]
env = dict(re.findall(r'^\s+(REQUARA_[A-Z0-9_]+):\s*"?(.*?)"?\s*$', text, re.M))
providers = re.search(r'^\s+providers:\s*(\S+)\s*$', text, re.M)
admins = re.search(r'^admins:\s*\[(.*)\]\s*$', text, re.M)
if not providers or not admins or "REQUARA_ALLOWED_DOMAINS" not in env:
    sys.exit(f"{sys.argv[1]} no longer has the settings e2e-server.sh reads (auth.providers, admins, extraEnv)")
env["REQUARA_AUTH_PROVIDERS"] = providers.group(1)
for k, v in env.items():
    print(f"export {k}={shlex.quote(v.replace('http://keycloak:8080', keycloak))}")
print("ADMINS=" + shlex.quote(admins.group(1)))
EOF
)
eval "$settings"
export REQUARA_AUTH_COMPANY_CLIENT_SECRET=$CLIENT_SECRET
echo "$ADMINS" | tr ', ' '\n\n' > "$STATE/admins.txt"
export REQUARA_ADMIN_EMAILS_FILE=$STATE/admins.txt
export REQUARA_ENV=dev REQUARA_ADDR=127.0.0.1:$PORT REQUARA_FRONTEND_URL=$FRONTEND REQUARA_PUBLIC_URL=$URL
# The pages the scripts ask the server for (/oauth2/callback.html) are static
# files; the unbuilt ones do, so no web build is needed. "ui built" serves the
# built UI instead, which has those pages too.
export REQUARA_STATIC_DIR=$STATIC

(cd server/api && go build -o "$STATE/requara" ./cmd/requara)
cargo build --manifest-path server/api/rust/Cargo.toml -p requara-cli
cp server/api/rust/target/debug/requara-cli "$STATE/requara-cli"
# REQUARA_E2E_RUST=1 starts the Rust server (server/api/rust) in place of the Go one, with the
# Go sidecar it needs for SAML and OpenAPI lint. Every script passes against it, as against Go.
# REQUARA_E2E_RUST=both keeps Go on the port and starts Rust next to it on the port + 10, with
# the same settings and database (the same public address), for dev/scripts/route_diff.py.
# REQUARA_E2E_RUST=proxy puts the strangler proxy on the port, with Rust behind it on the
# port + 10 and Go on the port + 11. The proxy's address is the public one, so sign-in comes
# back to it and the scripts reach Rust for every route in parity/claims.json, Go for the rest.
rust_bin=
if [ -n "${REQUARA_E2E_RUST:-}" ]; then
  (cd server/api && go build -o "$STATE/spec-tools" ./cmd/spec-tools)
  cargo build --manifest-path server/api/rust/Cargo.toml --bin requara-server
  rust_bin=$PWD/server/api/rust/target/debug/requara-server
  export REQUARA_SPEC_TOOLS=$STATE/spec-tools
fi

# The server reads Keycloak's metadata when it starts, so Keycloak first.
# Keycloak imports the realm before it answers, so once its own realm "master"
# answers and "acme" doesn't, waiting longer won't help.
kc_has() { curl -sf "$KC/realms/$1/.well-known/openid-configuration" >/dev/null; }
kc_running() { [ "$(docker inspect -f '{{.State.Running}}' "$KC_NAME" 2>/dev/null)" = true ]; }
printf "waiting for Keycloak"
for _ in $(seq 1 150); do
  kc_has acme && break
  kc_has master && break
  kc_running || break
  printf .; sleep 2
done; echo
if ! kc_has acme; then
  docker logs --tail 40 "$KC_NAME" >&2 || true
  if kc_has master; then
    die "Keycloak is up at $KC but the realm \"acme\" is missing: it did not import $STATE/realm/acme-realm.json (Keycloak's log is above)"
  elif ! kc_running; then
    die "Keycloak is not answering at $KC: its container $KC_NAME stopped (its log is above)"
  fi
  die "Keycloak is not answering at $KC after 5 minutes (its log is above)"
fi

go_bin=$STATE/requara
go_url=$URL
case ${REQUARA_E2E_RUST:-} in
  1) go_bin=$rust_bin ;;
  proxy) go_url=http://127.0.0.1:$((PORT + 11)) ;;
esac
(cd server/api && REQUARA_ADDR=127.0.0.1:${go_url##*:} exec "$go_bin") > "$STATE/server.log" 2>&1 &
server_pid=$!
printf "waiting for the server"
for _ in $(seq 1 60); do
  curl -sf "$go_url/healthz" >/dev/null && break
  kill -0 "$server_pid" 2>/dev/null || break
  printf .; sleep 1
done; echo
curl -sf "$go_url/healthz" >/dev/null || { tail -n 40 "$STATE/server.log" >&2; die "the server didn't start (its log is above)"; }
if [ "${REQUARA_E2E_RUST:-}" = both ] || [ "${REQUARA_E2E_RUST:-}" = proxy ]; then
  (cd server/api && REQUARA_ADDR=127.0.0.1:$((PORT + 10)) exec "$rust_bin") > "$STATE/rust.log" 2>&1 &
  rust_pid=$!
  for _ in $(seq 1 60); do curl -sf "http://127.0.0.1:$((PORT + 10))/healthz" >/dev/null && break; sleep 1; done
  curl -sf "http://127.0.0.1:$((PORT + 10))/healthz" >/dev/null || { tail -n 40 "$STATE/rust.log" >&2; die "the Rust server didn't start (its log is above)"; }
  echo "Rust server        http://127.0.0.1:$((PORT + 10))  (same settings and database as the Go server)"
fi
if [ "${REQUARA_E2E_RUST:-}" = proxy ]; then
  python3 -u dev/scripts/strangler_proxy.py --listen "127.0.0.1:$PORT" --go "$go_url" \
    --rust "http://127.0.0.1:$((PORT + 10))" > "$STATE/proxy.log" 2>&1 &
  proxy_pid=$!
  for _ in $(seq 1 30); do curl -sf "$URL/healthz" >/dev/null && break; sleep 1; done
  curl -sf "$URL/healthz" >/dev/null || { tail -n 40 "$STATE/proxy.log" >&2; die "the strangler proxy didn't start (its log is above)"; }
  echo "Strangler proxy    $URL  (Rust for the routes in parity/claims.json, Go for the rest)"
fi

export REQUARA_E2E_KEYCLOAK=$KC REQUARA_E2E_MAILPIT=http://localhost:$MAILPIT_PORT
if [ "$mode" = run ]; then
  for round in $(seq 1 "$rounds"); do
    for script in e2e_admin.py e2e_parity.py e2e_collections.py; do
      echo "== $script (run $round of $rounds)"
      case $script in
        e2e_collections.py) args=("$URL" "$STATE/requara-cli") ;;
        e2e_parity.py) args=("$URL" "$REQUARA_E2E_MAILPIT") ;;
        *) args=("$URL") ;;
      esac
      if ! python3 -u "dev/scripts/$script" "${args[@]}" 2>&1 | tee "$STATE/script.out"; then
        # The server's log first, the script's own failing line last.
        echo "-- the server's log, last 40 lines" >&2
        tail -n 40 "$STATE/server.log" >&2
        why="== $script failed (run $round of $rounds)"
        kill -0 "$server_pid" 2>/dev/null || why="$why: the server is no longer running"
        failed=$(grep '^FAIL' "$STATE/script.out" | tail -n 1 || true)
        [ -n "$failed" ] || failed=$(grep -v '^ *$' "$STATE/script.out" | tail -n 4 || true)
        die "$why"$'\n'"$failed"
      fi
    done
  done
  echo "== all three scripts passed, $rounds time(s)"
  exit 0
fi

cat <<EOF

End-to-end server  $URL  (its log: $STATE/server.log)
Keycloak           $KC  (realm acme, alex.chen / requara-dev)
EOF
if [ "$mode" = ui ]; then
  if [ "$FRONTEND" = "$URL" ]; then
    echo "Web UI             $URL  (the built UI in $STATIC)"
  else
    cat <<EOF
Web UI             $FRONTEND  (not started here; sign-in comes back to it)

Start that UI, in the checkout or worktree it comes from:
  (cd server/web && REQUARA_WEB_PORT=${FRONTEND##*:} REQUARA_API_URL=$URL npm run dev)
EOF
  fi
  cat <<EOF

Run the signed-in browser tests against it, from the same server/web:
  REQUARA_E2E_URL=$FRONTEND npm run e2e:stack
EOF
fi
if [ "$FRONTEND" = "$URL" ]; then
  cat <<EOF

Run the scripts against it, in any order, as often as you like:
  REQUARA_E2E_KEYCLOAK=$KC REQUARA_E2E_MAILPIT=$REQUARA_E2E_MAILPIT python3 dev/scripts/e2e_admin.py $URL
  python3 dev/scripts/e2e_parity.py $URL $REQUARA_E2E_MAILPIT
  python3 dev/scripts/e2e_collections.py $URL $STATE/requara-cli
EOF
fi
cat <<EOF

Ctrl-C stops it and removes its database, Keycloak and OpenBao.
EOF
# Ctrl-C ends the script from its trap, so getting past this line means the
# server stopped by itself.
code=0; wait "$server_pid" || code=$?
tail -n 40 "$STATE/server.log" >&2
die "the server stopped on its own (exit $code); its log is above"
