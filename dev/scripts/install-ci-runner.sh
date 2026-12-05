#!/usr/bin/env bash
# Installs one more GitHub Actions runner for this repository on this Mac, as a
# per-user launchd service (it starts again after a restart, once you log in).
# See dev/ci-runner.md.
#
#   dev/scripts/install-ci-runner.sh [name] [own-label] [folder]
#   dev/scripts/install-ci-runner.sh requara-mac-2 requara-2 ~/.github-actions/requara-2
#
# Needs: gh, signed in with admin rights on the repository. No sudo.
# The registration token is fetched from GitHub and handed straight to the
# runner's config command. It is never printed or written to a file; it
# expires after an hour and is only good for registering a runner.
set -euo pipefail

REPO="${REQUARA_REPO:-anilcharles/requara}"
NAME="${1:-requara-mac-2}"
OWN_LABEL="${2:-requara-2}"
DIR="${3:-$HOME/.github-actions/requara-2}"
FIRST_DIR="$HOME/.github-actions/requara" # read only: its PATH file is copied, nothing in it is changed

[ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] || { echo "This script is for an Apple silicon Mac." >&2; exit 1; }
[ ! -e "$DIR/.runner" ] || { echo "$DIR already holds a registered runner. Remove it first (dev/ci-runner.md)." >&2; exit 1; }

version=$(gh api repos/actions/runner/releases/latest --jq '.tag_name | ltrimstr("v")')
asset="actions-runner-osx-arm64-$version.tar.gz"
digest=$(gh api repos/actions/runner/releases/latest --jq ".assets[] | select(.name == \"$asset\") | .digest | ltrimstr(\"sha256:\")")
[ -n "$digest" ] || { echo "No checksum published for $asset." >&2; exit 1; }

mkdir -p "$DIR"
cd "$DIR"
echo "Downloading runner $version into $DIR"
curl -sSfL -o "$asset" "https://github.com/actions/runner/releases/download/v$version/$asset"
echo "$digest  $asset" | shasum -a 256 -c -
tar xzf "$asset"
rm "$asset"

# Jobs get the PATH saved at install time. Use the first runner's, so both
# runners find the same tools (Go, Node, cargo, docker, gh) whatever shell
# this script was started from.
if [ -f "$FIRST_DIR/.path" ]; then PATH="$(cat "$FIRST_DIR/.path")"; export PATH; fi

echo "Registering $NAME (labels: speklo, requara, $OWN_LABEL)"
./config.sh --unattended \
  --url "https://github.com/$REPO" \
  --token "$(gh api -X POST "repos/$REPO/actions/runners/registration-token" --jq .token)" \
  --name "$NAME" \
  --labels "speklo,requara,$OWN_LABEL" \
  --work _work

./svc.sh install
./svc.sh start
sleep 5
gh api "repos/$REPO/actions/runners" --jq '.runners[] | "\(.name)  \(.status)  \([.labels[].name] | join(","))"'
