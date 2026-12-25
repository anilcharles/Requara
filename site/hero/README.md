# Website hero recordings

The home page hero (`site/public/media/hero*.{webm,mp4}`, posters and stills) is a 30 s take of
the web app, dark and light: sign in to Fieldline Logistics through its Keycloak realm, List
shipments (200 OK), Create a shipment (201 Created, tests) on Staging, ask Ask Requara why Retrieve
a shipment returns 401 and apply its fix, run the collection, the mock servers, and a monitor's runs.

- The chat's provider is a stand-in with one written answer (`ask-provider.mjs`); the panel, the
  preview and Apply are the app's own.
- `compose.py` draws the mouse pointer and its clicks.
- `hero*.vtt` holds each scene's caption, which the page shows under the video. The captions are the
  `scene(...)` lines in `record.mjs`.

To record it again from the current code:

1. Start the dev stack's Postgres, S3 and Keycloak (`./dev/scripts/dev-up.sh`, or start those
   containers if they exist). The `fieldline` realm must be in Keycloak (`dev-up.sh` adds it).
2. Build the web UI: `cd server/web && npm ci && npm run core && npm run build`.
3. `site/hero/server.sh <state-dir>`: a throwaway server on http://localhost:28080 with its own
   OpenBao, database `requara_hero` (dropped and seeded fresh) and sign-in only through the
   Fieldline realm. `keycloak-redirect.py` lets the realm send people back to :28080.
4. For each theme: `node site/hero/record.mjs <dark|light> <take-dir>` (Firefox, through
   server/web's Playwright, or the Chromium at `HERO_CHROMIUM`), then `python3 site/hero/compose.py <take-dir> site/public/media/hero`
   (dark) or `.../hero-light` (light). Needs ffmpeg and Pillow.
5. The repository's README shows the same takes: for each theme,
   `python3 site/hero/compose.py <take-dir> docs/screenshots/demo-<dark|light> --readme`.
6. `site/hero/server.sh <state-dir> stop`.

Watch both videos to the end before you commit them: no real password or key on screen (the
password is the dev realm's test one and shows as dots), and the 200 and 201 responses visible.
