<div align="center">

<img src="branding/requara-icon.svg" alt="" width="96">

# Requara

**Design, mock and test APIs with your team, on your own servers.**

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/demo-light.webp">
  <img src="docs/screenshots/demo-dark.webp" alt="A 30 second tour of Requara: signing in, sending requests and checking tests, fixing a 401 with Ask Requara, then collection runs, mock servers and monitors">
</picture>

[![Website](https://img.shields.io/badge/Website-3D8BFF?style=for-the-badge)](https://anilcharles.github.io/Requara/)
[![Download](https://img.shields.io/badge/Download-2EA44F?style=for-the-badge)](https://anilcharles.github.io/Requara/download/)
[![Docs](https://img.shields.io/badge/Docs-6E56CF?style=for-the-badge)](https://anilcharles.github.io/Requara/docs/)
[![Self-host](https://img.shields.io/badge/Self--host-F2A900?style=for-the-badge)](https://anilcharles.github.io/Requara/self-host/)
[![Discord](https://img.shields.io/badge/Discord-5865F2?style=for-the-badge)](https://discord.gg/gHMr3du2s)
[![Latest desktop release](https://img.shields.io/github/v/release/anilcharles/requara?style=for-the-badge&filter=desktop-v*&label=Desktop)](https://github.com/anilcharles/requara/releases)
[![Latest server release](https://img.shields.io/github/v/release/anilcharles/requara?style=for-the-badge&filter=server-v*&label=Server)](https://github.com/anilcharles/requara/releases)
[![MIT license](https://img.shields.io/badge/License-MIT-555555?style=for-the-badge)](LICENSE)

</div>

## What you can do

- **Send requests** (HTTP, GraphQL, WebSocket, server-sent events) with collections, environments, secrets, scripts, tests and History.
- **Import your existing work** from Postman, Bruno, Insomnia, OpenAPI or cURL.
- **Restore** an earlier version of a team's request, environment or collection settings, or recover deleted items.
- **Run and monitor:** run a whole collection, or schedule a monitor that emails you when a run fails.
- **Mock** an API before its backend is built.
- **Design and publish** APIs with style checks and a list of changes, and update them when their OpenAPI file changes.
- **Ask Requara**, a chat that explains why a request fails and changes things only when you click Apply.
- **Use it from the terminal, CI or an AI assistant** with `requara-cli`, its [GitHub Action](https://anilcharles.github.io/Requara/docs/cli/#github-actions) and its MCP server.
- **Sign in your way:** Google, GitHub, Microsoft, company SSO or email links, with SCIM and an audit log.

## Get started

### Desktop app

Download the installer for your system from the [latest desktop release](https://github.com/anilcharles/requara/releases). The installers aren't signed with a publisher certificate yet, so your system blocks the first launch. These steps are temporary and go away once signing is in place.

- **macOS** (`.dmg`, Apple silicon or Intel): drag Requara to Applications. Then, in Terminal, run `xattr -dr com.apple.quarantine /Applications/Requara.app` (the app isn't signed with an Apple Developer ID yet), and open Requara from Applications. The `.dmg` has the same note.
- **Windows** (`requara_<version>_x64-setup.exe`): SmartScreen shows "Windows protected your PC". Click **More info**, then **Run anyway**.
- **Linux**: the AppImage (`chmod +x requara_<version>_x86_64.AppImage`, then run it), the `.deb` (`sudo apt install ./requara_<version>_amd64.deb`), or the `.tar.gz` (extract it and run the `requara` binary).

The app checks GitHub for a newer stable release when it starts and once a day, and offers it in the sidebar. There is no beta channel, so betas are never offered.

### Server

The server is one Docker image:

```sh
docker pull ghcr.io/anilcharles/requara:latest   # the newest release; pin one in production with :X.Y.Z
```

It needs Postgres, a secret store and object storage next to it: anything S3-compatible, or
[Azure Blob Storage](server/deploy/README.md#response-storage). For the store,
[choose one](server/deploy/README.md#choosing-where-secrets-are-kept): OpenBao, HashiCorp Vault,
Kubernetes Secrets, AWS, Azure or Google Cloud. By default, OpenBao is started for you. The Docker Compose
setup in [`server/deploy/docker-compose.yml`](server/deploy/docker-compose.yml) starts
all of them, preconfigured. Each server release attaches it as
`requara-selfhost-X.Y.Z.tar.gz`, with the version already pinned:

```sh
tar xzf requara-selfhost-*.tar.gz && cd requara
cp .env.example .env
echo you@your-company.com >> admins.txt
```

In `.env`, set your URL, your sign-in providers, who may join, and every value that says `change-me`. Then start it:

```sh
docker compose up -d
```

To try it without the bundle, copy the single Compose file from the website's
[Docker Compose docs](https://anilcharles.github.io/Requara/docs/docker-compose/).

Configuration and sign-in setup: [`server/deploy/README.md`](server/deploy/README.md).
On Kubernetes, use the Helm chart. It's versioned with the server, and by default runs its own
Postgres, OpenBao and S3 storage, like the Compose setup:

Put your sign-in provider's client secret in a Kubernetes Secret, save the example `values.yaml` from the
[Helm docs](https://anilcharles.github.io/Requara/docs/helm/), change it, then install:

```sh
helm install requara oci://ghcr.io/anilcharles/charts/requara \
  --namespace requara -f values.yaml
```

Every setting: [`server/deploy/helm/requara/values.yaml`](server/deploy/helm/requara/values.yaml).
Without `--version`, Helm installs the chart of the newest release.

## Two products

Requara ships as two products from this repo:

| Product | What it is | Where it's released |
|---|---|---|
| **Server** | One program, written in Rust, serving the API and the React web UI. Companies self-host it with Docker. | Docker image [`ghcr.io/anilcharles/requara`](https://github.com/anilcharles/requara/pkgs/container/requara), plus a Docker Compose bundle on each `server-vX.Y.Z` [release](https://github.com/anilcharles/requara/releases) |
| **Desktop** | A native GPUI app. Works on its own as a local API client; signing in to a team's server (Google, GitHub, Microsoft, company SSO, …) adds collaboration. | Installers for macOS, Windows and Linux on each `desktop-vX.Y.Z` [release](https://github.com/anilcharles/requara/releases) |

## Ask Requara

A chat about the open workspace, in the web app and the desktop app. It reads requests, environments and History, and proposes changes that are made only when you click Apply. Secret values are masked before anything goes to a provider. In the desktop app's own workspace you set up the provider (Anthropic, OpenRouter, a local model such as Ollama, or another OpenAI-compatible address); in an organization [an admin does](server/deploy/README.md#ask-requara). More on the website's [Docs page](https://anilcharles.github.io/Requara/docs/ask-requara/).

## Use Requara from Claude Code or Codex (MCP)

`requara-cli mcp` lets Claude Code, Codex or another MCP client read and change your collections, folders, requests and environments, send requests, run collections and read History, through a Requara server.

1. Build the CLI and put it on your `PATH`: `cargo install --path server/api/rust/cli`.
2. In Requara, open Settings › Preferences and turn on **MCP access** (off by default, for each person).
3. Create an API key there, or on the API keys page (`<your server>/settings/keys`, e.g. http://localhost:5173/settings/keys in dev). Its scopes decide what the assistant may change.
4. Add the server to Claude Code or to Codex:

```sh
claude mcp add requara -- requara-cli mcp --server http://localhost:8080 --key rk_…
codex mcp add requara -- requara-cli mcp --server http://localhost:8080 --key rk_…
```

Instead of `--server` and `--key` you can set `REQUARA_URL` and `REQUARA_API_KEY`; `--workspace` (or `REQUARA_WORKSPACE`) picks a workspace other than your current one. Each change is recorded in the audit log as you, marked MCP; secret values never leave the server. More on the website's [Docs page](https://anilcharles.github.io/Requara/docs/mcp/).

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) covers the layout of the repository, running it locally, the tests and releases.

## License

Requara is [MIT licensed](LICENSE). The bundled fonts keep their own [OFL licenses](desktop/assets/fonts).
