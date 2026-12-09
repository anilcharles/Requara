#!/usr/bin/env bash
# Starts the dev OpenBao and makes it ready for bao-bootstrap.sh. Safe to run
# again at any time: it only does what is still missing.
#
# The dev OpenBao keeps its data on disk, in .dev/openbao/ (ignored by Git), so
# the Transit keys that encrypt each workspace's environment secrets survive a
# restart or a reboot:
#
#   .dev/openbao/data/      everything OpenBao stores, encrypted
#   .dev/openbao/init.json  the unseal key and the first root token (dev only)
#   .dev/openbao/config.hcl written on every start
#
# It is unsealed from init.json, and the root token is still "root", as it was
# when this ran `bao server -dev`.
#
# An OpenBao from before this script, still running in memory (`-dev`), is
# moved over once: its Transit keys and the session key are copied out, it is
# stopped, and they are restored into the one that keeps its data.
#
# To start again from nothing: ./dev/scripts/dev-down.sh && rm -rf .dev/openbao
# (secrets saved in workspaces can't be read afterwards and must be re-entered).
set -euo pipefail
cd "$(dirname "$0")/../.."  # repo root: .dev/ lives here
umask 077                   # the unseal key and key copies are for this user only

export BAO_ADDR=${BAO_ADDR:-http://127.0.0.1:8200}
LISTEN=${BAO_ADDR#*://}
PORT=${LISTEN##*:}
STATE=$PWD/.dev/openbao
IMPORT=$STATE/import  # keys copied out of an in-memory OpenBao, until restored
mkdir -p "$STATE/data"

seal_status() { curl -s "$BAO_ADDR/v1/sys/seal-status" 2>/dev/null || true; }  # empty: nothing listens
field() { python3 -c 'import json,sys
try: print(json.load(sys.stdin).get(sys.argv[1], ""))
except ValueError: print("")' "$1"; }
init_field() { python3 -c 'import json,sys
v = json.load(open(sys.argv[1]))[sys.argv[2]]
print(v[0] if isinstance(v, list) else v)' "$STATE/init.json" "$1"; }

# --- an in-memory OpenBao from before: copy its keys out and stop it ---
if [ "$(seal_status | field storage_type)" = inmem ]; then
  echo "the running OpenBao keeps its data in memory: moving its keys to one that keeps them (.dev/openbao)"
  export BAO_TOKEN=${BAO_TOKEN:-root}
  rm -rf "$IMPORT.tmp"; mkdir -p "$IMPORT.tmp/transit"
  keys=$(bao list -format=json transit/keys 2>/dev/null | python3 -c 'import json,sys
try: print("\n".join(json.load(sys.stdin)))
except ValueError: pass')
  for key in $keys; do
    # A key can only be copied out once it allows it; this can't be undone, which is fine for dev.
    bao write "transit/keys/$key/config" exportable=true allow_plaintext_backup=true >/dev/null
    bao read -field=backup "transit/backup/$key" > "$IMPORT.tmp/transit/$key"
    [ -s "$IMPORT.tmp/transit/$key" ] || { echo "could not copy the Transit key $key; the running OpenBao is left as it is" >&2; exit 1; }
  done
  bao kv get -mount=secret -field=hash_key requara/dev/session > "$IMPORT.tmp/session" 2>/dev/null || rm -f "$IMPORT.tmp/session"
  # Keys left from a move that didn't finish are newer than nothing but older
  # than these; these are what the running OpenBao has now.
  rm -rf "$IMPORT"; mv "$IMPORT.tmp" "$IMPORT"
  pids=$(lsof -nP -t -iTCP:"$PORT" -sTCP:LISTEN 2>/dev/null || true)
  [ -n "$pids" ] || { echo "could not find the OpenBao process on port $PORT; stop it and run this again" >&2; exit 1; }
  # shellcheck disable=SC2086
  kill $pids
  for _ in $(seq 1 30); do [ -z "$(seal_status)" ] && break; sleep 1; done
  [ -z "$(seal_status)" ] || { echo "the in-memory OpenBao on port $PORT didn't stop" >&2; exit 1; }
  rm -f .dev/bao.pid
  unset BAO_TOKEN
fi

# --- start ---
if [ -z "$(seal_status)" ]; then
  echo "starting OpenBao on $LISTEN (data in .dev/openbao)"
  cat > "$STATE/config.hcl" <<EOF
storage "file" {
  path = "$STATE/data"
}

listener "tcp" {
  address     = "$LISTEN"
  tls_disable = true # dev only, on this machine
}

api_addr      = "$BAO_ADDR"
disable_mlock = true
ui            = true
EOF
  nohup bao server -config="$STATE/config.hcl" > .dev/bao.log 2>&1 &
  echo $! > .dev/bao.pid
  printf "waiting for OpenBao"
  for _ in $(seq 1 60); do [ -n "$(seal_status)" ] && break; printf .; sleep 1; done; echo
  [ -n "$(seal_status)" ] || { tail -n 20 .dev/bao.log >&2; echo "OpenBao didn't start" >&2; exit 1; }
fi

# --- first run: initialize, and keep the unseal key ---
if [ "$(seal_status | field initialized)" != True ]; then
  [ ! -e "$STATE/init.json" ] || { echo "OpenBao has no data but $STATE/init.json exists; to start again: ./dev/scripts/dev-down.sh && rm -rf .dev/openbao" >&2; exit 1; }
  bao operator init -key-shares=1 -key-threshold=1 -format=json > "$STATE/init.json.tmp"
  mv "$STATE/init.json.tmp" "$STATE/init.json"
fi

# --- unseal ---
if [ "$(seal_status | field sealed)" = True ]; then
  [ -s "$STATE/init.json" ] || { echo "OpenBao on $LISTEN is sealed and $STATE/init.json (its unseal key) is missing; to start again: ./dev/scripts/dev-down.sh && rm -rf .dev/openbao" >&2; exit 1; }
  bao operator unseal "$(init_field unseal_keys_b64)" >/dev/null
fi
printf "waiting for OpenBao to be ready"
for _ in $(seq 1 60); do curl -sf "$BAO_ADDR/v1/sys/health" >/dev/null && break; printf .; sleep 1; done; echo
curl -sf "$BAO_ADDR/v1/sys/health" >/dev/null || { tail -n 20 .dev/bao.log >&2; echo "OpenBao isn't ready" >&2; exit 1; }

# --- what `bao server -dev` used to give: the root token "root" and KV v2 at secret/ ---
if [ -s "$STATE/init.json" ] && ! BAO_TOKEN=root bao token lookup >/dev/null 2>&1; then
  # (bao warns that a chosen token ID is weaker than a generated one: fine for dev)
  out=$(BAO_TOKEN=$(init_field root_token) bao token create -id=root -policy=root -orphan -ttl=0 2>&1) || { echo "$out" >&2; exit 1; }
fi
export BAO_TOKEN=${BAO_TOKEN:-root}
mounts=$(bao secrets list -format=json)
grep -q '"secret/"' <<<"$mounts" || bao secrets enable -path=secret kv-v2 >/dev/null
grep -q '"transit/"' <<<"$mounts" || bao secrets enable transit >/dev/null

# --- restore what was copied out of the in-memory OpenBao ---
if [ -d "$IMPORT" ]; then
  restored=0
  for file in "$IMPORT"/transit/*; do
    [ -f "$file" ] || continue
    key=$(basename "$file")
    if ! bao read "transit/keys/$key" >/dev/null 2>&1; then
      bao write "transit/restore/$key" backup=@"$file" >/dev/null
      restored=$((restored + 1))
    fi
  done
  if [ -f "$IMPORT/session" ] && ! bao kv get -mount=secret requara/dev/session >/dev/null 2>&1; then
    bao kv put -mount=secret requara/dev/session hash_key=@"$IMPORT/session" >/dev/null
  fi
  rm -rf "$IMPORT"
  echo "moved $restored Transit key(s) over; restart the API (REQUARA_ADMIN_EMAILS=alex@acme.dev go run ./cmd/requara) so it signs in to this OpenBao"
fi
