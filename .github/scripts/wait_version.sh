#!/usr/bin/env bash
# Waits until a server answers /api/version, and fails if it names another version.
#   wait_version.sh <base-url> <version>
set -euo pipefail
for _ in $(seq 1 90); do
  if body="$(curl -fsS "$1/api/version" 2>/dev/null)"; then
    got="$(jq -r .version <<<"$body")"
    [ "$got" = "$2" ] && { echo "$1 runs $got"; exit 0; }
    echo "::error::$1 answers version $got, not $2"; exit 1
  fi
  sleep 2
done
echo "::error::$1/api/version did not answer in 3 minutes"
exit 1
