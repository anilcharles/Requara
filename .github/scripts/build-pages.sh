#!/usr/bin/env bash
# Builds the product website in two trees and packs them into one folder for
# GitHub Pages:
#   stable  -> <out>/            base /Requara/       from the newest stable release
#   beta    -> <out>/beta/       base /Requara/beta/  from the newest beta release
# Each tree is built from the commit its release tag points at, never from HEAD.
# Needs git (full history and tags), node + npm and gh (GH_TOKEN with contents read).
set -euo pipefail

OUT="${1:?usage: build-pages.sh <out-dir>}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# Newest published, non-draft release of one kind (stable or beta), server-v* or desktop-v*.
newest_tag() {
  local kind="$1" filter
  if [ "$kind" = beta ]; then filter='.isPrerelease'; else filter='(.isPrerelease|not)'; fi
  gh release list --limit 200 --json tagName,isPrerelease,isDraft,publishedAt \
    -q "[.[] | select((.isDraft|not) and $filter and (.tagName|test(\"^(server|desktop)-v\")))] | sort_by(.publishedAt) | reverse | .[0].tagName // \"\""
}

# True if the commit has a site/ folder whose config reads SITE_BASE (a site cut
# before the base was configurable would link to the wrong place under /beta/).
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
  # The stable base /Requara/ is a prefix of /Requara/beta/, so for stable the
  # beta paths must be absent instead of being counted as a match.
  local index="$src/site/dist/index.html"
  if ! grep -q "${base}_astro/" "$index"; then
    echo "::error::the $name tree (commit $sha) does not use the base $base; its site/ predates SITE_BASE" >&2
    exit 1
  fi
  if [ "$base" != /Requara/beta/ ] && grep -q '/Requara/beta/' "$index"; then
    echo "::error::the $name tree (commit $sha) links to the beta site (/Requara/beta/)" >&2
    exit 1
  fi
  mv "$src/site/dist" "$WORK/$name"
}

stable_tag="$(newest_tag stable)"
beta_tag="$(newest_tag beta)"

stable_sha="$(source_commit "$stable_tag")"
echo "stable tree: tag ${stable_tag:-none} commit $stable_sha"

if [ -n "$beta_tag" ]; then
  beta_sha="$(source_commit "$beta_tag")"
  echo "beta tree: tag $beta_tag commit $beta_sha"
else
  beta_sha="$stable_sha"
  echo "beta tree: no beta release yet, /beta/ is a copy of the stable commit $stable_sha"
fi

build_tree "$stable_sha" /Requara/ stable
build_tree "$beta_sha" /Requara/beta/ beta

rm -rf "$OUT"
mkdir -p "$OUT/beta"
cp -R "$WORK/stable/." "$OUT/"
cp -R "$WORK/beta/." "$OUT/beta/"
echo "packed $(find "$OUT" -type f | wc -l | tr -d ' ') files into $OUT"
