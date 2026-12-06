#!/usr/bin/env bash
# Checks which processes install-local.sh would quit before installing.
# Builds and installs nothing: it runs `install-local.sh --running` against a
# stand-in app (a small program that only waits) in a temporary folder.
#   desktop/scripts/install-local.test.sh
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/install-local.sh"
tmp="$(mktemp -d)"
pids=()
cleanup() {
  for pid in "${pids[@]:-}"; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  rm -rf "$tmp"
}
trap cleanup EXIT

# The folder's real name has capitals and a "+"; "link" is a symbolic link to it.
mkdir -p "$tmp/Apps+1/Requara.app/Contents/MacOS" "$tmp/other/Requara.app/Contents/MacOS" "$tmp/Apps+11"
ln -s "Apps+1" "$tmp/link"
# A copy of /bin/sleep is not allowed to run on macOS, so the stand-in is built.
printf '#include <unistd.h>\nint main(void) { sleep(300); return 0; }\n' > "$tmp/wait.c"
cc -o "$tmp/requara" "$tmp/wait.c"
cp "$tmp/requara" "$tmp/Apps+1/Requara.app/Contents/MacOS/requara"
cp "$tmp/requara" "$tmp/other/Requara.app/Contents/MacOS/requara"

"$tmp/Apps+1/Requara.app/Contents/MacOS/requara" & installed=$!; pids+=("$installed")
"$tmp/other/Requara.app/Contents/MacOS/requara" & pids+=("$!")
"$tmp/requara" & pids+=("$!")
# The same copy, started through the link.
"$tmp/link/Requara.app/Contents/MacOS/requara" & linked=$!; pids+=("$linked")
sleep 1

failed=0
check() { # check <what> <want> <app dir> [<folder to run from>]
  local got
  got="$(cd "${4:-$tmp}" && REQUARA_APP_DIR="$3" "$script" --running | sort -n | tr '\n' ' ')"
  if [ "$got" = "$2" ]; then
    echo "ok: $1"
  else
    echo "FAILED: $1: got '$got', want '$2'"
    failed=1
  fi
}
want="$(printf '%s\n' "$installed" "$linked" | sort -n | tr '\n' ' ')"
check "the folder as it is" "$want" "$tmp/Apps+1"
check "a trailing slash" "$want" "$tmp/Apps+1/"
check "a relative folder" "$want" "Apps+1" "$tmp"
check "a relative folder with dots" "$want" "../Apps+1/." "$tmp/other"
check "a symbolic link to the folder" "$want" "$tmp/link"
# Only where names differing in case are the same file (the usual macOS disk).
if [ -e "$tmp/APPS+1" ]; then
  check "another letter case" "$want" "$tmp/APPS+1"
else
  echo "skipped: another letter case (this disk tells the cases apart)"
fi
# "+" is not a pattern, and nothing runs from an empty or a new folder.
check "a folder whose name is a pattern of another" "" "$tmp/Apps+11"
check "a folder that does not exist yet" "" "$tmp/new/folder"
exit "$failed"
