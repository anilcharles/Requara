#!/usr/bin/env bash
# Takes dark and light screenshots from the signed app in /Applications.
# Usage: shot.sh <out-dir>   (extra REQUARA_SHOT_* variables are passed through)
# Examples (see the REQUARA_SHOT_* list in desktop/src/app.rs):
#   Auth tab on the reference data:  REQUARA_SHOT_REF=1 REQUARA_SHOT_TAB=auth
#   Lower Auth fields and footer:    REQUARA_SHOT_TAB=auth REQUARA_SHOT_AUTH=oauth2:password REQUARA_SHOT_SCROLL=auth-end
#   OAuth grant-type menu:           REQUARA_SHOT_TAB=auth REQUARA_SHOT_AUTH=oauth2 REQUARA_SHOT_ZOOM=130 REQUARA_SHOT_DIALOG=grant-type
set -euo pipefail
out="${1:?usage: shot.sh <out-dir>}"
app=/Applications/Requara.app
sig="$(codesign -dvv "$app" 2>&1 || true)"
if [[ "$sig" != *"Authority=Apple Development"* ]]; then
  echo "refusing: $app is not signed with the Apple Development identity; run desktop/scripts/install-local.sh" >&2
  exit 1
fi
mkdir -p "$out"
for t in dark light; do
  REQUARA_SHOT="$out/req-$t.png" REQUARA_SHOT_THEME="$t" REQUARA_SHOT_WAIT="${REQUARA_SHOT_WAIT:-4}" \
    "$app/Contents/MacOS/requara" 2>&1 | grep -i screenshot || true
done
