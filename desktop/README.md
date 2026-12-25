# Requara desktop

A native app built with [GPUI](https://gpui.rs) through [gpui-kit](https://gpui-kit.com).
It works on its own, with no account: build requests and send them from this computer.
Signing in to a team's Requara server is optional and adds the shared workspace.

![Requara desktop request screen in dark mode: List users, GET with query params, and a 200 OK JSON response](../docs/screenshots/desktop-dark.png)

![Requara desktop request screen in light mode, showing the same request and response](../docs/screenshots/desktop-light.png)

## What it does

- **My requests (no account):** method, URL, headers and body; Send runs from this computer
  (`src/local.rs`). Requests are saved in `<config dir>/Requara/requests.json`.
- **Sign in to collaborate (optional):** enter the team's server; the app checks
  `GET /api/version` (refusing API levels it doesn't support, `SUPPORTED_API` in `src/api.rs`),
  lists the server's sign-in options from `GET /auth/providers` (Google, GitHub, Microsoft,
  company SSO, …), and opens the chosen one in the browser. The app never sees a password
  (RFC 8252 loopback + PKCE, see `src/auth.rs`). The session token is kept in the OS keychain
  and lasts 30 days. Local requests keep working signed in or out.
- **APIs:** the workspace's APIs and their endpoints. Signed in, create one or import an OpenAPI
  file, edit it in Design, update it from its file, publish it and read its docs
  (`src/app/design.rs`).
- **Requests:** saved requests by collection; send one and see the response. Signed in to a
  team, **New request** adds it to the team's workspace (in Scratch, or in a collection or API
  from its menu); **New request on this computer** keeps it to yourself.
- **Version history:** in a team's workspace, see and restore the earlier versions of a request or
  an environment, and bring back what is in Recently deleted (`src/app/versions.rs`).
- **Import:** Postman, Bruno and Insomnia collections, Requara files (.zip) and cURL commands, signed
  in or not (`src/imports.rs`, `src/app/transfer.rs`).
- **WebSocket requests:** connect from this computer to a `ws://` or `wss://` address, send and
  receive messages, and keep the ones you send often with the request (`src/socket.rs`,
  `src/app/websocket.rs`). In a team's workspace too, where the request is shared with the web app.
  Variables are filled in, except secret ones. The connection lasts while the request's tab is open.
- **A team's collections:** rename or delete one from its menu in the sidebar, if you can edit; a
  deleted one is in Recently deleted. An API's menu has Open in Design and Open docs
  (`src/app/transfer.rs`).
- **Mock servers:** URLs, status and today's call counts.
- **Ask Requara:** a chat about the open workspace (`src/ask.rs`, `src/app/ask.rs`). It reads
  requests, environments and History, and proposes changes that you apply one by one. On this
  computer you choose who answers (Anthropic, OpenRouter, a local model such as Ollama, or another
  OpenAI-compatible address) in "Set up Ask Requara" (`src/app/ask_setup.rs`); keys are kept in the
  OS keychain. In an organization's workspace its server answers, with the models an admin allows.
  Values of secret variables are masked before anything is sent.
- **Updates:** the app checks this repo's GitHub releases when it starts and once a day (or from
  "Check for updates…" in the account menu). When a newer release exists, a row appears at the
  bottom of the sidebar; its dialog shows the release notes and downloads, verifies (SHA-256) and
  installs the update (macOS `.dmg`, Windows installer, Linux AppImage). Installs from a system
  package (`.deb`, pacman) are sent to the release page instead (`src/update.rs`).

## Look and zoom

- The request screen follows the Requara design: dark by default, light too, blue accent `#3D8BFF`.
- Fonts: Plus Jakarta Sans for the UI and JetBrains Mono for code, both bundled in `assets/fonts/` (OFL licences alongside).
- UI zoom: Cmd/Ctrl `+` and `-` change it, Cmd/Ctrl `0` resets it to 100%. The range is 80% to 150% in 10% steps, saved in the settings file.

## Run

```sh
cargo run                 # with the dev stack running, sign in via http://localhost:5173
cargo test
```

Linux needs: `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libdbus-1-dev`.

## Package

```sh
cargo install cargo-packager --locked
cargo packager --release   # → target/packages/
```

Icons come from `assets/icons/`, rendered from `branding/requara-icon.svg` by
`cargo run --manifest-path ../branding/icongen/Cargo.toml`.
Code signing (Apple Developer ID, Windows) isn't configured yet.

## Installing a local build

`scripts/install-local.sh` builds the release app, puts it in `/Applications/Requara.app` and signs it.

Signing matters for the keychain. Requara stores its sign-in in the macOS keychain, and macOS checks the app's code identity before it lets the app read that item. An ad-hoc signature changes with every build, so the keychain asks for the login password again after each install. Signing with a stable identity keeps the grant.

- `REQUARA_SIGN_IDENTITY` sets the identity (hash or name). If unset, the first "Apple Development" identity in `security find-identity -v -p codesigning` is used.
- With no identity (CI), the app is signed ad hoc.
- Hardened runtime is on when signing with an identity. `REQUARA_NO_RUNTIME=1` turns it off for a local build.
- `REQUARA_APP_DIR` changes the install folder (default `/Applications`).

The first launch after switching to a stable identity asks once for the keychain password; choose "Always Allow". Later installs with the same identity do not ask again.

Contributors using Claude Code: the `desktop-install` skill (`.claude/skills/desktop-install/SKILL.md`) sets the same rules for building, installing and taking screenshots, so the app doesn't trigger keychain prompts.
