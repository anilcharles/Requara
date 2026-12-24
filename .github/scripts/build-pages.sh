#!/usr/bin/env bash
# Builds the product website (stable) into one folder for GitHub Pages:
#   stable  -> <out>/            base /Requara/       from the newest stable release
# The site is built from the commit its release tag points at, never from HEAD.
# Needs git (full history and tags), node + npm and gh (GH_TOKEN with contents read).
#
# The site carries a fingerprint of what it was built from (site-source.txt).
# With ONLY_IF_CHANGED=true nothing is built when the live site has the same
# fingerprint. Comparing with the live site, not with the previous release,
# keeps a change whose publish failed. Writes publish=true|false to GITHUB_OUTPUT.
set -euo pipefail

FINGERPRINT=site-source.txt
LIVE_URL="${LIVE_URL:-https://anilcharles.github.io/Requara/}"

OUT="${1:?usage: build-pages.sh <out-dir>}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# Newest published, non-draft, non-pre-release server-v* or desktop-v* release.
newest_tag() {
  gh release list --limit 200 --json tagName,isPrerelease,isDraft,publishedAt \
    -q '[.[] | select((.isDraft|not) and (.isPrerelease|not) and (.tagName|test("^(server|desktop)-v")))] | sort_by(.publishedAt) | reverse | .[0].tagName // ""'
}

# True if the commit has a site/ folder whose config reads SITE_BASE (a site cut
# before the base was configurable would link to the wrong place).
has_site_base() {
  git cat-file -e "$1:site/package.json" 2>/dev/null &&
    git show "$1:site/astro.config.mjs" 2>/dev/null | grep -q SITE_BASE
}

# Prints the fallback commit for a release cut before the site could take a base:
# origin/main, so a deploy never builds from a branch. Only until origin/main has
# SITE_BASE (the commit that adds it, on a pull request) does it use this run's
# commit, which is then the pull request's own site. Deploys run on main only,
# where both are the same commit.
fallback_commit() {
  local sha
  sha="$(git rev-parse --verify -q origin/main^{commit} || true)"
  if [ -n "$sha" ] && has_site_base "$sha"; then
    echo "$sha"
    return
  fi
  sha="${GITHUB_SHA:-$(git rev-parse HEAD)}"
  if ! has_site_base "$sha"; then
    echo "::error::neither origin/main nor this run's commit ($sha) has a site/ that takes SITE_BASE" >&2
    exit 1
  fi
  echo "$sha"
}

# Prints the commit a tree is built from. If that commit has no site/ folder
# (a release cut before the site could take a base), falls back to the fallback commit (origin/main) and says so.
source_commit() {
  local tag="$1" sha=""
  if [ -n "$tag" ]; then
    sha="$(git rev-parse --verify -q "$tag^{commit}" || true)"
    if [ -z "$sha" ]; then
      echo "::error::release tag $tag is not in this checkout" >&2
      exit 1
    fi
    if has_site_base "$sha"; then
      echo "$sha"
      return
    fi
    echo "::warning::tag $tag ($sha) has no site/ folder that takes SITE_BASE; building from the fallback commit instead" >&2
  fi
  fallback_commit
}

# build_tree <commit> <base> <name>: builds site/ from that commit under <base>
# and leaves the result in $WORK/<name>.
build_tree() {
  local sha="$1" base="$2" name="$3" src="$WORK/src-$3"
  mkdir -p "$src"
  git archive "$sha" site | tar -x -C "$src"
  (
    cd "$src/site"
    npm ci --no-audit --no-fund
    SITE_BASE="$base" npm run build
  )
  # A tree built under the wrong base would link to the other site: refuse it.
  # Assets always sit under the base, so the base's _astro/ path must be there.
  local index="$src/site/dist/index.html"
  if ! grep -q "${base}_astro/" "$index"; then
    echo "::error::the $name tree (commit $sha) does not use the base $base; its site/ predates SITE_BASE" >&2
    exit 1
  fi
  mv "$src/site/dist" "$WORK/$name"
}

# fingerprint <commit>: a hash of all that goes into the built site: site/ at that
# commit, without the video recorder and the tests, and this script. Releases,
# versions and download links aren't in it: the pages load them from GitHub.
fingerprint() {
  local files
  files="$(git ls-tree -r "$1" -- site)"
  {
    grep -vE $'\tsite/(hero|test)/' <<<"$files"
    git hash-object "$0"
  } | sha256sum | cut -d' ' -f1
}

# The live site's fingerprint, or nothing if it has none or can't be read (then
# the site is published).
live_fingerprint() {
  curl -fsSL --retry 3 --max-time 20 "$LIVE_URL$FINGERPRINT" || true
}

set_publish() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "publish=$1" >> "$GITHUB_OUTPUT"; fi
}

stable_tag="$(newest_tag)"

stable_sha="$(source_commit "$stable_tag")"
echo "stable tree: tag ${stable_tag:-none} commit $stable_sha"

new="$(fingerprint "$stable_sha")"
if [ "${ONLY_IF_CHANGED:-}" = true ]; then
  live="$(live_fingerprint)"
  echo "fingerprint: live ${live:-unknown}, this release $new"
  if [ "$live" = "$new" ]; then
    echo "::notice::Nothing on the website changed since it was last published; skipping it."
    set_publish false
    exit 0
  fi
fi

build_tree "$stable_sha" /Requara/ stable
echo "$new" > "$WORK/stable/$FINGERPRINT"

rm -rf "$OUT"
mkdir -p "$OUT"
cp -R "$WORK/stable/." "$OUT/"
echo "packed $(find "$OUT" -type f | wc -l | tr -d ' ') files into $OUT"
set_publish true
