# CI runners

CI runs on two self-hosted GitHub Actions runners on the same Mac. Both are
per-user launchd services: they start when the owner logs in, also after a
restart.

| Runner | Folder | Labels | Jobs pinned to it |
|---|---|---|---|
| `requara-mac` | `~/.github-actions/requara` | `self-hosted, macOS, ARM64, speklo, requara, requara-1` | Desktop builds (CI and release): cargo's build folder and `cargo-packager` are in its tool folder |
| `requara-mac-2` | `~/.github-actions/requara-2` | `self-hosted, macOS, ARM64, speklo, requara, requara-2` | Everything that uses Docker (image builds in CI and release, the kind cluster) |

Every other job asks for `[self-hosted, speklo]` and takes whichever runner is
free. A runner runs one job at a time, so sending all Docker jobs to
`requara-2` keeps them from overlapping (colima has 4 CPUs and 8 GB), and a
waiting job is queued, never cancelled.

Each runner has its own tool folder (`_work/_tool`: Go, Node, gitleaks,
cargo-audit). A new runner downloads these the first time a job needs them.

## Install the second runner

Needs `gh`, signed in with admin rights on the repository. No sudo.

```sh
dev/scripts/install-ci-runner.sh            # requara-mac-2, label requara-2, ~/.github-actions/requara-2
```

The script downloads the current runner release and checks its checksum,
registers it, and installs and starts the launchd service
(`~/Library/LaunchAgents/actions.runner.anilcharles-requara.requara-mac-2.plist`,
logs in `~/Library/Logs/actions.runner.anilcharles-requara.requara-mac-2/`).
The registration token comes from `gh api` and goes straight to the runner's
config command; it is never printed or stored.

The first runner's own label is added on GitHub, not in its folder:

```sh
id=$(gh api repos/anilcharles/requara/actions/runners --jq '.runners[] | select(.name == "requara-mac") | .id')
gh api -X POST "repos/anilcharles/requara/actions/runners/$id/labels" -f 'labels[]=requara-1'
```

Check both are online:

```sh
gh api repos/anilcharles/requara/actions/runners --jq '.runners[] | "\(.name) \(.status) \([.labels[].name] | join(","))"'
```

## Remove the second runner

First point the Docker jobs (`requara-2` in `.github/workflows/`) at another
runner, or they wait forever.

```sh
cd ~/.github-actions/requara-2
./svc.sh stop
./svc.sh uninstall
./config.sh remove --token "$(gh api -X POST repos/anilcharles/requara/actions/runners/remove-token --jq .token)"
cd .. && rm -rf requara-2
```
