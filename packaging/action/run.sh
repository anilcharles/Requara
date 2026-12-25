#!/usr/bin/env bash
# The step of ../../action.yml: downloads a released requara-cli, checks it against the
# release's checksums and runs one collection. Exits as requara-cli does (1: a test failed
# or a request errored; 2: it could not run). Runs on Linux, macOS (bash 3.2) and Windows
# (Git Bash).
set -euo pipefail

releases=https://github.com/anilcharles/Requara/releases/download

die() {
  echo "::error::$*"
  exit 2
}

export REQUARA_URL="${INPUT_SERVER_URL:-${REQUARA_URL:-}}"
export REQUARA_API_KEY="${INPUT_API_KEY:-${REQUARA_API_KEY:-}}"
export REQUARA_WORKSPACE="${INPUT_WORKSPACE:-${REQUARA_WORKSPACE:-}}"
REQUARA_URL="${REQUARA_URL%/}"

[ -n "$REQUARA_URL" ] || die "Set server-url to your Requara server."
[ -n "$REQUARA_API_KEY" ] || die "Set api-key to a secret holding a Requara API key. Workflows of pull requests from forks get no secrets."
[ -n "${INPUT_COLLECTION:-}" ] || die "Set collection to the collection to run."
# A secret is masked already; this covers a key that did not come from one.
echo "::add-mask::$REQUARA_API_KEY"

reporter="${INPUT_REPORTER:-cli}"
report="${INPUT_REPORT_FILE:-}"
case "$reporter" in
  cli) ;;
  junit) report="${report:-requara-results.xml}" ;;
  json) report="${report:-requara-results.json}" ;;
  *) die "reporter must be cli, junit or json, not \"$reporter\"." ;;
esac

case "${RUNNER_OS:-}" in
  Linux) os=linux ext=tar.gz exe=requara-cli ;;
  macOS) os=darwin ext=tar.gz exe=requara-cli ;;
  Windows) os=windows ext=zip exe=requara-cli.exe ;;
  *) die "No requara-cli for the runner system \"${RUNNER_OS:-}\"." ;;
esac
case "${RUNNER_ARCH:-}" in
  X64) arch=amd64 ;;
  ARM64) arch=arm64 ;;
  *) die "No requara-cli for the runner processor \"${RUNNER_ARCH:-}\"." ;;
esac
# Windows on ARM runs the x64 build.
[ "$os" = windows ] && arch=amd64
file="requara-cli-$os-$arch.$ext"

version="${INPUT_VERSION:-}"
version="${version#server-}"
version="${version#v}"
if [ -z "$version" ]; then
  # The server redirects /api/downloads/<file> to the release of its own version. Only the
  # version is taken from that answer: the files always come from GitHub.
  headers="$(curl -sSIL --retry 3 --max-time 60 "$REQUARA_URL/api/downloads/requara-cli-checksums.txt")" ||
    echo "Could not ask $REQUARA_URL for its version."
  version="$(printf '%s\n' "${headers:-}" | tr -d '\r' |
    sed -n 's#^[Ll]ocation:.*/releases/download/server-v\([0-9A-Za-z.-]*\)/requara-cli-checksums\.txt.*#\1#p')"
  version="${version%%$'\n'*}"
  [ -n "$version" ] || die "$REQUARA_URL did not say which requara-cli version it needs. Check that the runner can reach it, or set the version input."
fi
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "version must look like 1.2.3, not \"$version\"."

temp="${RUNNER_TEMP:-/tmp}"
if command -v cygpath >/dev/null; then temp="$(cygpath -u "$temp")"; fi
dir="$(mktemp -d "$temp/requara-cli.XXXXXX")"
trap 'rm -rf "$dir"' EXIT

echo "Downloading requara-cli $version ($file)"
for name in "$file" requara-cli-checksums.txt; do
  curl -fsSL --retry 3 -o "$dir/$name" "$releases/server-v$version/$name" ||
    die "Could not download $name of release server-v$version."
done

# Names are relative from here on: tar would read "D:\..." as another computer.
(
  cd "$dir"
  want="$(tr -d '\r' <requara-cli-checksums.txt | awk -v f="$file" '$2 == f || $2 == "*" f { print $1 }')"
  [ -n "$want" ] || die "requara-cli-checksums.txt of server-v$version does not list $file."
  if command -v sha256sum >/dev/null; then
    got="$(sha256sum "$file")"
  else
    got="$(shasum -a 256 "$file")"
  fi
  [ "${got%% *}" = "$want" ] || die "$file does not match its published checksum."
  if [ "$ext" = zip ]; then
    # Windows' own tar reads zip files; Git Bash has no unzip and its tar can't.
    "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$file" "$exe"
  else
    tar xzf "$file" "$exe"
  fi
)

args=(run)
[ -z "${INPUT_ENVIRONMENT:-}" ] || args+=("--env=$INPUT_ENVIRONMENT")
[ -z "${INPUT_DATA_FILE:-}" ] || args+=("--data=$INPUT_DATA_FILE")
[ -z "${INPUT_ITERATIONS:-}" ] || args+=("--iterations=$INPUT_ITERATIONS")
[ -z "${INPUT_DELAY:-}" ] || args+=("--delay=$INPUT_DELAY")
args+=("--reporter=$reporter")
if [ -n "$report" ]; then
  mkdir -p "$(dirname -- "$report")"
  args+=("--out=$report")
fi
# After "--", a name that starts with a dash is still a name.
args+=(-- "$INPUT_COLLECTION")

status=0
"$dir/$exe" "${args[@]}" || status=$?

echo "cli-version=$version" >>"$GITHUB_OUTPUT"
# 2 means that nothing ran, so a file there is from earlier.
if [ -n "$report" ] && [ "$status" -ne 2 ] && [ -f "$report" ]; then
  echo "report=$report" >>"$GITHUB_OUTPUT"
  # With the other reporters requara-cli prints its summary itself.
  [ "$reporter" != cli ] || cat -- "$report"
fi
exit "$status"
