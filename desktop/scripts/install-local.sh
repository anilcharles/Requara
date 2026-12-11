#!/usr/bin/env bash
# Builds the release desktop app, puts it in /Applications and signs it.
#
# Signing: the keychain grants Requara access to its own items by the app's
# code identity. An ad-hoc signature changes with every build, so macOS asks
# for the keychain password again on each install. Signing with a stable
# identity (Apple Development or Developer ID) keeps that grant.
#
#   REQUARA_SIGN_IDENTITY  the identity hash or name to sign with. If unset,
#                          the first "Apple Development" identity is used.
#                          With none (CI), the app is signed ad hoc.
#   REQUARA_APP_DIR        where to install (default /Applications).
#   REQUARA_FEATURES       extra cargo features (e.g. screenshot).
#
# Hardened runtime is on for stable identities. Set REQUARA_NO_RUNTIME=1 to
# drop it for local builds.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# The folder as the system names it, found once: REQUARA_APP_DIR may end in a
# slash, be relative to where the script was started, go through a symbolic
# link or be typed in another letter case.
app_dir="${REQUARA_APP_DIR:-/Applications}"
mkdir -p "$app_dir"
app_dir="$(cd "$app_dir" && pwd -P)"
app="$app_dir/Requara.app"

# A running copy must quit first: copying over its binary breaks its code pages.
# Only the copy installed here: the dev server (`go run ./cmd/requara`) is
# also a process called "requara" and must keep running.
# A process is a running copy when its program is the very file installed
# here (`-ef`: the same file, however its path is written). Nothing is matched
# as text or as a pattern, so no other process can be taken for it.
running_copies() {
  local pid prog
  ps -axo pid=,comm= | while read -r pid prog; do
    # A relative name would be read against this script's folder, not the
    # process's own, and could match another program: only full paths count.
    case "$prog" in
      /*) if [ "$prog" -ef "$1" ]; then echo "$pid"; fi ;;
    esac
  done
}
# `install-local.sh --running` only lists them (used by install-local.test.sh).
if [ "${1:-}" = "--running" ]; then
  running_copies "$app/Contents/MacOS/requara"
  exit 0
fi
cd "$here"

# The app's version is the crate's (release-please keeps it in Cargo.toml).
version="$(awk -F'"' '/^\[/ {in_package = ($0 == "[package]")} in_package && /^version[[:space:]]*=/ {print $2; exit}' Cargo.toml)"
if [ -z "$version" ]; then
  echo "could not read the version from $here/Cargo.toml" >&2
  exit 1
fi

cargo build --release ${REQUARA_FEATURES:+--features "$REQUARA_FEATURES"}

identity="${REQUARA_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  identity="$(security find-identity -v -p codesigning 2>/dev/null | awk '/Apple Development/ {print $2; exit}')"
fi

# The bundle is built in a folder of its own and swapped in at the end (below).
# Writing into the installed bundle in place rewrites the pages of a copy that
# is still running from it, and the kernel kills that copy (Invalid Page,
# #747). A rename swaps whole folders instead, so a running copy keeps the old
# files. Nothing is copied into the installed bundle before the swap.
final_app="$app"
staging="$app_dir/.Requara.staging.$$.app"
trap 'rm -rf "$staging"' EXIT
rm -rf "$staging"
mkdir -p "$staging/Contents"
# Keep the Info.plist of an existing install, except for its version, which is
# set to the crate's on every run.
[ -f "$final_app/Contents/Info.plist" ] && cp "$final_app/Contents/Info.plist" "$staging/Contents/Info.plist"
app="$staging"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/requara "$app/Contents/MacOS/requara"
if [ ! -f "$app/Contents/Info.plist" ]; then
  cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>requara</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>dev.requara.desktop</string>
  <key>CFBundleName</key><string>Requara</string>
  <key>CFBundleDisplayName</key><string>Requara</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
fi
# requara://signin?server=… opens the app's sign-in options (#539). Set on
# every run, so an install made before the scheme existed gets it too.
plutil -replace CFBundleURLTypes -json '[{"CFBundleURLName":"Requara sign-in","CFBundleURLSchemes":["requara"]}]' "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
echo "version $version"
cp assets/icons/icon.icns "$app/Contents/Resources/icon.icns"
rm -rf "$app/Contents/_CodeSignature"

if [ -n "$identity" ]; then
  runtime=(--options runtime)
  [ "${REQUARA_NO_RUNTIME:-0}" = "1" ] && runtime=()
  codesign --force --deep "${runtime[@]}" --sign "$identity" "$app"
  echo "signed with $identity"
else
  codesign --force --deep --sign - "$app"
  echo "no signing identity found: signed ad hoc"
fi
codesign --verify --deep --strict "$app"
codesign -dv "$app" 2>&1 | grep -E "Authority|TeamIdentifier|Signature" || true

# Quit the copies still running from the installed app, then swap the new
# bundle in. The old folder is removed only after the new one is in place.
for pid in $(running_copies "$final_app/Contents/MacOS/requara"); do
  kill "$pid" 2>/dev/null || true
done
sleep 1
rm -rf "$final_app.old"
[ -e "$final_app" ] && mv "$final_app" "$final_app.old"
mv "$staging" "$final_app"
rm -rf "$final_app.old"
trap - EXIT
codesign --verify --deep --strict "$final_app"
echo "installed $final_app"
