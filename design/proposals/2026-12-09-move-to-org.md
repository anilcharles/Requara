# Desktop: move a local collection to the organization (#541, part of #540) (approved 2026-12-09)

Approved by the planner for the owner (until the beta review), with no changes.
Mockup: `2026-12-09-move-to-org.html` (same folder; dark/light switch at the top right).
Artifact: https://claude.ai/artifact/88ZvMdT4zAxGWGBHL5r9oi
Desktop only. Code: the collection menu is `local_collection_items` in `desktop/src/app/local_ws.rs`; local storage is `desktop/src/local.rs`.

## Decided

1. **Menu item** "Move to organization…" in the local collection's "…" menu, after "Rename…", before the separator and "Delete".
2. **Signed out:** the item stays visible, disabled (`--rq-text-muted`, aria-disabled), with "Sign in first" right-aligned in 12 px `--rq-text-muted`.
3. **Name clash:** if the target workspace already has a collection with that name, the moved one is named "<name> (2)" (then (3)…), shown as a warning row in the confirm dialog. The move is not blocked.
4. **Order of work:** the local copy is removed only after the server has the collection, folders, requests and environment. On any failure the local collection is unchanged and anything half-created on the server is deleted.
5. **Workspace picker** only when the organization has more than one workspace; defaults to the current one.

## Copy

- Confirm title: "Move “Users API” to Acme?"
- Body: "It will be shared with your organization and synced. It's removed from this computer once the move finishes."
- List rows: "Folders", "Requests", "Environments" (value like "1 (Local, 4 variables)")
- Field label: "Workspace"
- Clash: "**Acme already has “Users API”.** This one will be added as “Users API (2)”."
- Buttons: "Cancel" (focused first), "Move to Acme" (primary)
- Progress title: "Moving “Users API”…"; steps: "Created the collection in Acme", "Uploading requests (7 of 12)", "Uploading the environment", "Removing it from this computer"
- Done toast (5 s, role=status): "Moved “Users API” to Acme." + "Close"
- Failed title: "Couldn't move “Users API”"; error row with the reason (e.g. "The server didn't answer in time."); body "Nothing was changed: “Users API” is still on this computer, and nothing was left behind in Acme."; buttons "Close", "Try again" (primary)

## Exact values

| Item | Value |
|---|---|
| Menu | `--rq-raise`, 1 px `--rq-line2`, radius 8, padding 4, width 240; item 30 px high, padding 0 8, radius 6, 13 px; hover `--rq-hover`; separator 1 px `--rq-line`, margin 4 0 |
| Focused item | 2 px `--rq-focus` outline, -2 px offset |
| Dialog | max 440 wide, `--rq-canvas`, 1 px `--rq-line2`, radius 12, padding 20/24, shadow 0 16 48 rgba(0,0,0,.4); title 16/600; body 13 `--rq-dim`; scrim rgba(0,0,0,.55) |
| What-moves list | 1 px `--rq-line`, radius 8, padding 8/12, 13 px `--rq-dim`, values `--rq-text` 500 right-aligned |
| Select | 32 px, radius 8, 1 px control line #737379, field fill |
| Warn / error rows | radius 8, padding 8/12, 13 px; warn-soft / err-soft fills, bold lead in `--rq-warn` / `--rq-err` |
| Buttons | kit 28 px, radius 8; primary `--rq-accent` fill, white 13/600 |
| Progress | 4 px, radius 2, `--rq-line2` track, `--rq-accent` fill; steps 13 px, 24 px rows: done `--rq-dim` with `--rq-ok` ✓, current `--rq-text` 500 with 14 px spinner, pending `--rq-text-muted` |
| Toast | bottom-right 16 px, `--rq-raise`, 1 px `--rq-line2`, radius 8, padding 10/12, 13 px, ✓ `--rq-ok`, 5 s |
| Moved collection | appears under the organization section, expanded and selected |
| Behaviour | confirm: role=alertdialog, focus on Cancel, Esc cancels. Moving: no Esc, Cancel disabled. Failed: focus on Try again |

No new values.

## Web vs desktop

Desktop only: the web has no local workspace.
