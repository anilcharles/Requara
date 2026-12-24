#!/usr/bin/env bash
# Builds and starts the dev server (server/api/rust) on :8080, after dev-up.sh:
#
#   ./dev/scripts/server.sh                      sign-in through ACME ("company") and email (dev/dev.env)
#   ./dev/scripts/server.sh dev/fieldline.env    with the settings of another file
#
# A setting already in the environment wins over the file's.
set -euo pipefail
cd "$(dirname "$0")/../.."  # repo root
env_file=$PWD/${1:-dev/dev.env}
mkdir -p .dev
# The helper for OpenAPI lint, change detection and SAML; the server runs it as a child process.
(cd server/spec-tools && go build -o ../../.dev/spec-tools .)
export REQUARA_SPEC_TOOLS=$PWD/.dev/spec-tools
cd server/api  # the server looks for its OpenBao credentials in ../../.dev
given=$(export -p)
set -a
# shellcheck disable=SC1090
. "$env_file"
set +a
eval "$given"
exec cargo run --manifest-path rust/Cargo.toml --bin requara-server
