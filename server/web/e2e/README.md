# End-to-end tests (Playwright)

Run from `server/web`. The browsers are Playwright's own; install them once per
Playwright version (pinned in `package.json`) with `npx playwright install chromium firefox`.
Set `PLAYWRIGHT_BROWSERS_PATH` to keep them somewhere other than your home folder; CI keeps
them in the runner's tool folder.

## Set A: signed out (`npm run e2e`)

The app in its signed-out, in-browser mode ("My workspace"), served from the built UI
(`npm run core && npm run build` first) by `vite preview` on port 4319
(`REQUARA_E2E_PORT` to change it). Runs on Chromium and Firefox, on every pull request
(CI job `web-e2e`). In CI each job run picks a free port of its own and prints it in its log,
because the two runners share one Mac and two runs can overlap; if the port is taken the run
fails, it never uses another run's server.

Nothing outside the test is reached (`support/app.ts`):

- The API the requests go to, `https://api.requara.test`, does not exist. Signed out, the app
  sends with the browser's `fetch` from a web worker, which Playwright's route interception
  sees in both browsers, so the `target` fixture answers every call and records what was sent.
- The server's own routes (`/api`, `/auth`, `/mock`, `/scim`) answer "not signed in".
- A request to any other address is blocked and fails the test.

Every test starts with an empty browser profile, so with the first-use data only.

| File | What it covers |
|---|---|
| `request.spec.ts` | Create a request, send it, read the status, body and headers; save, reload |
| `params.spec.ts` | Query parameters in the URL and in Params are sent together, once (#57) |
| `snippet.spec.ts` | The code snippet in each language |
| `environments.spec.ts` | Environments: `{{variables}}` in the URL and a header; switching |
| `import.spec.ts` | Importing Postman, Bruno and Insomnia collections and a cURL command (`fixtures/`) |
| `design.spec.ts` | Design: editing an endpoint, checks, publishing, discarding, a changed path, narrow windows (#1126) |
| `docs.spec.ts` | An imported API's reference page: moving between endpoints, samples, the OpenAPI download, narrow windows (#1126) |
| `theme.spec.ts` | Light and dark, kept across a reload |
| `phone.spec.ts` | On a phone: the sidebar as a menu, the stacked request page, no page wider than the window (#1110) |
| `select.spec.ts` | A narrow Select's list keeps a menu's width; other menus keep theirs (#99) |

## Set B: signed in (`npm run e2e:stack`)

`stack/` runs against a real server and signs in through Keycloak as the dev users
(`alex.chen` and `priya.raman`, password `requara-dev`; `REQUARA_E2E_PASSWORD` to change it):

```sh
./dev/scripts/dev-up.sh
./dev/scripts/server.sh
npm run dev
REQUARA_E2E_URL=http://localhost:5173 npm run e2e:stack
```

`REQUARA_E2E_URL` is the address the app is opened at: the Vite dev server in front of the
server, or the server itself when it serves the built UI (`REQUARA_STATIC_DIR`). It must be
the server's `REQUARA_FRONTEND_URL` (sign-in comes back there), and Keycloak must allow it as
a redirect: the dev realm allows `http://localhost:5173` to `5179`. To run against a second
copy on other ports, see "A second copy on other ports" in the repo's README. Without
`REQUARA_E2E_URL` every test is skipped and says why.
These tests are not part of the pull-request job.

To leave the dev server and its data alone, run them against the throwaway end-to-end server
(`dev/scripts/e2e-server.sh`, on top of `dev-up.sh`; its database, Keycloak and OpenBao are
removed when it stops). `ui` tells it where the UI is, and it sets its frontend URL and its
Keycloak's redirect to match, so any free port works:

```sh
# with the UI of this checkout or worktree (from the repo root, then server/web)
./dev/scripts/e2e-server.sh ui http://localhost:5174
REQUARA_WEB_PORT=5174 REQUARA_API_URL=http://localhost:18080 npm run dev
REQUARA_E2E_URL=http://localhost:5174 npm run e2e:stack

# or with the built UI (npm run core && npm run build), served by that server
./dev/scripts/e2e-server.sh ui built
REQUARA_E2E_URL=http://localhost:18080 npm run e2e:stack
```

The script prints these commands with the ports it really uses (`REQUARA_E2E_SERVER_PORT` moves the
server; `npm run e2e`, set A, has its own `REQUARA_E2E_PORT`).

Each test creates its own team workspace with a unique name, so runs can repeat against the
same server; nothing is deleted afterwards. They run one at a time: the server remembers each
person's current workspace, so two tests signed in as the same person would change it under
each other. Signed in, requests are sent by the server, so they go to the server under test
itself (`/api/version`, `/auth/providers`) instead of a stub.

The workspace menu is driven with the keyboard: each run adds workspaces, and past about twenty
of them the menu's last items are below the window, where they can't be clicked.

## The README screenshots (`npm run screenshots`)

`screenshots.spec.ts` writes `docs/screenshots/web-dark.png` and `web-light.png` (1440×900):
the "Users API" collection from `fixtures/users-api.postman_collection.json` with "List users"
open and the response from `fixtures/list-users.json`. The data and the response time are
fixed, the fonts are loaded and the page has stopped changing before each shot, and Chromium
draws without the GPU, so two runs give the same files. Build the UI first, as for set A.
