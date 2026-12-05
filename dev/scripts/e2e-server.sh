#!/usr/bin/env bash
# Starts a local server that the end-to-end scripts pass against, next to the
# normal dev server and without touching its data.
#
#   ./dev/scripts/dev-up.sh              first: Postgres, S3 and Mailpit come from it
#   ./dev/scripts/e2e-server.sh          start the server and wait; Ctrl-C stops it
#   ./dev/scripts/e2e-server.sh run [n]  start it, run e2e_admin.py, e2e_parity.py
#                                        and e2e_collections.py n times (default 1)
#                                        against that one server, then stop it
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
# Other ports: REQUARA_E2E_PORT, REQUARA_E2E_KEYCLOAK_PORT, REQUARA_E2E_BAO_PORT.
set -euo pipefail
cd "$(dirname "$0")/../.."  # repo root

PORT=${REQUARA_E2E_PORT:-18080}
KC_PORT=${REQUARA_E2E_KEYCLOAK_PORT:-18081}
BAO_PORT=${REQUARA_E2E_BAO_PORT:-18200}
URL=http://localhost:$PORT
KC=http://localhost:$KC_PORT
DB=requara_e2e_$PORT
BUCKET=requara-e2e-$PORT
KC_NAME=requara-e2e-keycloak-$PORT
STATE=$PWD/.dev/e2e-$PORT
VALUES=server/deploy/helm/requara/ci/kind-values.yaml
COMPOSE=(docker compose -f dev/docker-compose.yml)

mode=${1:-up}
rounds=${2:-1}
case $mode in
  up|run) ;;
  *) echo "usage: $0 [run [times]]" >&2; exit 2 ;;
esac

for port in "$PORT" "$KC_PORT" "$BAO_PORT"; do
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    echo "port $port is in use: is another e2e-server.sh running? (REQUARA_E2E_PORT, REQUARA_E2E_KEYCLOAK_PORT and REQUARA_E2E_BAO_PORT pick other ports)" >&2
    exit 1
  fi
done
psql() { "${COMPOSE[@]}" exec -T postgres psql -U requara -d postgres -v ON_ERROR_STOP=1 -q "$@"; }
if ! psql -c 'select 1' >/dev/null 2>&1 || ! curl -sf http://localhost:8025/api/v1/info >/dev/null; then
  echo "the dev Postgres and Mailpit aren't running: start them with ./dev/scripts/dev-up.sh" >&2
  exit 1
fi

server_pid= bao_pid=
cleanup() {
  trap - EXIT INT TERM
  echo "stopping the end-to-end server and removing what it used"
  [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null
  [ -n "$bao_pid" ] && kill "$bao_pid" 2>/dev/null
  docker rm -f "$KC_NAME" >/dev/null 2>&1
  psql -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)" || echo "could not drop the database $DB" >&2
  echo "s3.bucket.delete -name $BUCKET" | "${COMPOSE[@]}" exec -T s3 weed shell >/dev/null 2>&1
  rm -rf "$STATE"
}
trap 'status=$?; cleanup; exit $status' EXIT
trap 'exit 130' INT TERM

rm -rf "$STATE"
mkdir -p "$STATE/realm"

# --- Keycloak: the dev realm with what this server adds, as in CI ---
image=$(sed -n 's/^ *image: *\(quay\.io\/keycloak\/keycloak:.*\)$/\1/p' dev/docker-compose.yml)
python3 server/deploy/helm/requara/ci/e2e-realm.py dev/infra/keycloak/acme-realm.json "$URL" > "$STATE/realm/acme-realm.json"
docker rm -f "$KC_NAME" >/dev/null 2>&1 || true
docker run -d --name "$KC_NAME" -p "127.0.0.1:$KC_PORT:8080" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD=admin \
  -e KC_HOSTNAME="$KC" \
  -v "$STATE/realm:/opt/keycloak/data/import:ro" \
  "$image" start-dev --import-realm >/dev/null

# --- OpenBao: only what the server reads ---
export BAO_ADDR=http://127.0.0.1:$BAO_PORT BAO_TOKEN=root
bao server -dev -dev-no-store-token -dev-root-token-id=root -dev-listen-address="127.0.0.1:$BAO_PORT" > "$STATE/bao.log" 2>&1 &
bao_pid=$!
printf "waiting for OpenBao"; until curl -sf "$BAO_ADDR/v1/sys/health" >/dev/null; do printf .; sleep 1; done; echo
bao kv put -mount=secret requara/dev/postgres url="postgres://requara:requara@localhost:5433/$DB?sslmode=disable" >/dev/null
bao kv put -mount=secret requara/dev/s3 endpoint="localhost:9000" access_key="requara" secret_key="requara-dev-s3" bucket="$BUCKET" >/dev/null
bao kv put -mount=secret requara/dev/smtp addr="localhost:1025" from="Requara <no-reply@requara.local>" >/dev/null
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
echo "$ADMINS" | tr ', ' '\n\n' > "$STATE/admins.txt"
export REQUARA_ADMIN_EMAILS_FILE=$STATE/admins.txt
export REQUARA_ENV=dev REQUARA_ADDR=127.0.0.1:$PORT REQUARA_FRONTEND_URL=$URL REQUARA_PUBLIC_URL=$URL
# The pages the scripts ask the server for (/oauth2/callback.html) are static
# files; the unbuilt ones do, so no web build is needed.
export REQUARA_STATIC_DIR=$PWD/server/web/public

(cd server/api && go build -o "$STATE/requara" ./cmd/requara && go build -o "$STATE/requara-cli" ./cmd/requara-cli)

# The server reads Keycloak's metadata when it starts, so Keycloak first.
printf "waiting for Keycloak"
for _ in $(seq 1 150); do
  curl -sf "$KC/realms/acme/.well-known/openid-configuration" >/dev/null && break
  printf .; sleep 2
done; echo
curl -sf "$KC/realms/acme/.well-known/openid-configuration" >/dev/null || { docker logs --tail 40 "$KC_NAME" >&2; echo "Keycloak didn't start" >&2; exit 1; }

(cd server/api && exec "$STATE/requara") > "$STATE/server.log" 2>&1 &
server_pid=$!
printf "waiting for the server"
for _ in $(seq 1 60); do
  curl -sf "$URL/healthz" >/dev/null && break
  kill -0 "$server_pid" 2>/dev/null || break
  printf .; sleep 1
done; echo
curl -sf "$URL/healthz" >/dev/null || { tail -n 40 "$STATE/server.log" >&2; echo "the server didn't start" >&2; exit 1; }

export REQUARA_E2E_KEYCLOAK=$KC
if [ "$mode" = run ]; then
  for round in $(seq 1 "$rounds"); do
    for script in e2e_admin.py e2e_parity.py e2e_collections.py; do
      echo "== $script (run $round of $rounds)"
      case $script in
        e2e_collections.py) args=("$URL" "$STATE/requara-cli") ;;
        *) args=("$URL") ;;
      esac
      python3 "dev/scripts/$script" "${args[@]}" || { tail -n 40 "$STATE/server.log" >&2; echo "== $script failed" >&2; exit 1; }
    done
  done
  echo "== all three scripts passed, $rounds time(s)"
  exit 0
fi

cat <<EOF

End-to-end server  $URL  (its log: $STATE/server.log)
Keycloak           $KC  (realm acme, alex.chen / requara-dev)

Run the scripts against it, in any order, as often as you like:
  REQUARA_E2E_KEYCLOAK=$KC python3 dev/scripts/e2e_admin.py $URL
  python3 dev/scripts/e2e_parity.py $URL
  python3 dev/scripts/e2e_collections.py $URL $STATE/requara-cli

Ctrl-C stops it and removes its database, Keycloak and OpenBao.
EOF
wait "$server_pid"
