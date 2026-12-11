# Desktop: move a collection to the organization (#541) (approved 2026-12-11)

Approved by planner-run in place of the owner (beta rule), with one change (point 2 below, wording). Mockup: `2026-12-11-desktop-move-to-org.html` (same folder; dark/light switch top right). Artifact: https://claude.ai/artifact/QbWNBu5uJwJCbMqwDexQpG
Builds on the sign-in options spec (`2026-12-09-desktop-signin-options.md`, #539). Web has no move flow; the web's "Copy to team workspace" modal (`server/web/src/shell/CopyToTeam.tsx`) is the pattern.

## Decided

1. **All-or-nothing.** The local collection is removed only after every step succeeds. On failure nothing local changes; any half-created server parts are removed (see `beta-review.md`, #541 rollback).
2. **Secret values move** with the collection, because the local copy is deleted. The confirm dialog says in plain words, before the user clicks Move: "Secret values are sent to {org} in this move. Nothing is deleted from this Mac until the move succeeds."
3. **Target** is the one signed-in organization, read-only. No picker.
4. **Signed out:** the menu item stays visible and disabled, with the hint "Sign in to an organization first".
5. Menu item sits after Duplicate, before Export: "Move to {org}…". Shown when signed in.
6. Every item in the list starts checked; an unticked item stays on this Mac and the dialog says the move is partial.

## Exact values

| Item | Value |
|---|---|
| Menu item | Height 30, padding 0 10, radius 6, 13/500 `--rq-dim`; hover `--rq-hover`, 100 ms; focus ring 2 px `--rq-focus`, offset 2 |
| Dialog | 440 wide, padding 24, gap 16, radius 12, `--rq-popover`, 1 px `--rq-line2`, `--rq-shadow`; scrim `--rq-scrim` (rgba 0,0,0,.45 dark / .25 light). Esc closes unless moving |
| Title | 18/24, weight 700; Close ghost button 28 px, top right |
| List | 1 px `--rq-line2`, radius 8, rows 28 high; checkbox 16 px radius 4, checked `--rq-accent` with `--rq-on-accent` tick |
| Buttons | 28 high, radius 7, 13/600. Primary `--rq-accent`/`--rq-on-accent`, hover `#5AA0FF`, pressed `#3580E6`. Cancel first, focused on open |
| Progress | 6 px bar, fill `--rq-accent`, track `--rq-raise`; step text 12 `--rq-text-muted`; Cancel and Move disabled while moving |
| Error | 9 % `--rq-err` fill, 24 % border, radius 8, padding 10 12, icon 16 px; title 13/600; body 12/16 `--rq-dim`; role "alert" |
| Empty collection | Move disabled; "This collection has no requests yet." |
| Motion | Hover 100 ms; dialog fade 150 ms; none under Reduce Motion |
| Layout | Dialog fixed 440, centred; no clipping at 1024 or 1440 (24 px margins) |
| Tokens | Existing only. No new values |

## Web and desktop

| Topic | Web (today) | Desktop |
|---|---|---|
| Entry | Header "Copy to team workspace"; keeps the personal copy | Collection menu "Move to {org}…"; the collection leaves this Mac |
| Dialog | Modal 520, target select, checklist, progress | Same structure, 440, one fixed target |
| Secrets | Blanked; re-enter them | Moved and sent to the organization (point 2) |
| Failure | Failed items listed | Local removed only after full success |

Checks for the build: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; signed-in move checked on the server (`./dev/scripts/dev-up.sh`); visual-checker compares built screens with the mockup, both themes.
