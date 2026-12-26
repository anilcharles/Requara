# Checking a release

Do this after features are released, to confirm that everything a user reads matches what shipped.

1. Read the notes of the releases (`gh release list`, then `gh release view <tag>`) and list each
   new or changed feature.
2. For each item, check the website, the [README](../../README.md), the docs, the
   [self-hosting guide](../../server/deploy/README.md), the Helm chart's values and both apps.
   Names, options and limits should be the same everywhere.
3. Confirm that the release has its files (the list is at the top of
   [release.yml](../../.github/workflows/release.yml)).
4. Confirm that the website was published. It is built from the newest stable release tag, so a
   website change merged on its own goes live with the next release.
5. Go through the [website checklist](../../site/CHECKLIST.md) on the live site,
   https://anilcharles.github.io/Requara/, including every page at phone and desktop width, light
   and dark.
