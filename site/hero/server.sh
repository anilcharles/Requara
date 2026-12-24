#!/usr/bin/env bash
# Throwaway Requara server for recording the website hero (site/hero/README.md).
# Needs the dev stack's Postgres (:5433), S3 (:9000) and Keycloak (:8081, realm "fieldline").
# Own OpenBao (dev mode, :28200), own database requara_hero, own bucket, sign-in only through
# the Fieldline Logistics realm. Serves the web UI built in server/web/dist on :28080.
#   site/hero/server.sh <state-dir>     start (writes bao.pid, server.pid and logs there)
#   site/hero/server.sh <state-dir> stop
set -euo pipefail
ST="${1:?usage: server.sh <state-dir> [stop]}"; mkdir -p "$ST"; ST="$(cd "$ST" && pwd)"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
if [ "${2:-}" = stop ]; then
  for p in server bao ask; do [ -s "$ST/$p.pid" ] && kill "$(cat "$ST/$p.pid")" 2>/dev/null || true; rm -f "$ST/$p.pid"; done
  exit 0
fi
cd "$ROOT"
FIELDLINE_SECRET="$(python3 site/hero/keycloak-redirect.py)"
psql() { docker compose -f dev/docker-compose.yml exec -T postgres psql -U requara -d postgres -v ON_ERROR_STOP=1 -q "$@"; }
export BAO_ADDR=http://127.0.0.1:28200 BAO_TOKEN=root
bao server -dev -dev-no-store-token -dev-root-token-id=root -dev-listen-address=127.0.0.1:28200 > "$ST/bao.log" 2>&1 &
echo $! > "$ST/bao.pid"
until curl -sf $BAO_ADDR/v1/sys/health >/dev/null; do sleep 1; done
bao kv put -mount=secret requara/dev/postgres url="postgres://requara:requara@localhost:5433/requara_hero?sslmode=disable" >/dev/null
bao kv put -mount=secret requara/dev/s3 endpoint="localhost:9000" access_key="requara" secret_key="requara-dev-s3" bucket="requara-hero" >/dev/null
bao kv put -mount=secret requara/dev/smtp addr="localhost:1025" from="Requara <no-reply@requara.local>" >/dev/null
bao kv put -mount=secret requara/dev/session hash_key="$(openssl rand -hex 32)" >/dev/null
bao secrets enable transit >/dev/null
bao policy write requara-backend dev/infra/openbao/policies/requara-backend.hcl >/dev/null
bao auth enable approle >/dev/null
bao write auth/approle/role/requara-backend token_policies=requara-backend token_ttl=1h token_max_ttl=24h secret_id_ttl=0 >/dev/null
export BAO_ROLE_ID=$(bao read -field=role_id auth/approle/role/requara-backend/role-id)
export BAO_SECRET_ID=$(bao write -f -field=secret_id auth/approle/role/requara-backend/secret-id)
unset BAO_TOKEN
# A fresh database each time, so the demo workspace is seeded as on a first start.
psql -c 'DROP DATABASE IF EXISTS requara_hero WITH (FORCE)' -c 'CREATE DATABASE requara_hero'
export REQUARA_ENV=dev REQUARA_ADDR=127.0.0.1:28080 REQUARA_FRONTEND_URL=http://localhost:28080 REQUARA_PUBLIC_URL=http://localhost:28080
export REQUARA_STATIC_DIR="$ROOT/server/web/dist" REQUARA_ORG_NAME="Fieldline Logistics"
export REQUARA_ADMIN_EMAILS=dana.okafor@fieldline.example REQUARA_ALLOWED_DOMAINS=fieldline.example
export REQUARA_AUTH_PROVIDERS=fieldline REQUARA_AUTH_FIELDLINE_NAME="Fieldline Logistics"
export REQUARA_AUTH_FIELDLINE_ISSUER=http://localhost:8081/realms/fieldline REQUARA_AUTH_FIELDLINE_CLIENT_ID=requara-web
# The dev realm's client secret, as the running Keycloak has it.
export REQUARA_AUTH_FIELDLINE_CLIENT_SECRET="$FIELDLINE_SECRET"
export REQUARA_ALLOW_PRIVATE_NETWORK=true REQUARA_BACKUP_METHOD=off
# The provider that Ask Requara asks, and the API its question is about.
node site/hero/ask-provider.mjs > "$ST/ask.log" 2>&1 &
echo $! > "$ST/ask.pid"
# The Rust server, as in the image, and the Go helper it runs for OpenAPI.
(cd server/api && go build -o "$ST/spec-tools" ./cmd/spec-tools)
export REQUARA_SPEC_TOOLS="$ST/spec-tools"
cargo build --locked --manifest-path server/api/rust/Cargo.toml --bin requara-server
BIN="${CARGO_TARGET_DIR:-$ROOT/server/api/rust/target}/debug/requara-server"
(cd server/api && exec "$BIN") > "$ST/server.log" 2>&1 &
echo $! > "$ST/server.pid"
for _ in $(seq 1 60); do curl -sf http://localhost:28080/healthz >/dev/null && break; sleep 1; done
curl -sf http://localhost:28080/healthz >/dev/null && echo "server up on http://localhost:28080" || { tail -30 "$ST/server.log"; exit 1; }
