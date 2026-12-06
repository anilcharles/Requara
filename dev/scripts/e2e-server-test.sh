#!/usr/bin/env bash
# Checks what e2e-server.sh does with its arguments before it starts anything:
# a wrong or missing web UI address must stop it with a message that says what
# it needs, and the Keycloak realm must allow the UI's address exactly once.
# Starts no server, container or database, so it runs anywhere:
#
#   ./dev/scripts/e2e-server-test.sh
set -uo pipefail
cd "$(dirname "$0")/../.."  # repo root

failed=0
# refuses <exit code> <text the message must contain> <arguments...>
refuses() {
  local want=$1 text=$2 out code=0
  shift 2
  out=$(./dev/scripts/e2e-server.sh "$@" 2>&1) || code=$?
  if [ "$code" != "$want" ] || [[ $out != *"$text"* ]]; then
    echo "FAIL  e2e-server.sh $*: exit $code (expected $want), expected the message to contain \"$text\", got:"
    printf '%s\n' "$out" | sed 's/^/      /'
    failed=1
  else
    echo "  ok  e2e-server.sh $*: refused, exit $code"
  fi
}

refuses 2 '"ui" needs to know which web UI' ui
refuses 2 '"ui" needs to know which web UI' ui http://localhost:5174 extra
refuses 2 '"ftp://localhost:5174" is not a web UI address' ui ftp://localhost:5174
refuses 2 '"http://localhost:5174/app" is not a web UI address' ui http://localhost:5174/app
refuses 2 '"http://localhost" is not a web UI address' ui http://localhost
refuses 2 "is this server's own address" ui "http://localhost:${REQUARA_E2E_SERVER_PORT:-18080}"
refuses 2 'usage:' bogus
refuses 2 'usage:' up extra

# The realm: the UI's address is allowed as a redirect, once, whether the
# development realm already had it (5173 to 5179) or not.
realm() { python3 server/deploy/helm/requara/ci/e2e-realm.py dev/infra/keycloak/acme-realm.json "$1"; }
for address in http://localhost:5174 http://localhost:6001; do
  if realm "$address" | python3 -c '
import json, sys
address = sys.argv[1]
web = next(c for c in json.load(sys.stdin)["clients"] if c["clientId"] == "requara-web")
assert web["redirectUris"].count(address + "/auth/callback") == 1, web["redirectUris"]
assert web["webOrigins"].count(address) == 1, web["webOrigins"]
' "$address"; then
    echo "  ok  the realm allows $address once"
  else
    echo "FAIL  the realm for $address"
    failed=1
  fi
done

[ "$failed" = 0 ] && echo "all checks passed"
exit "$failed"
