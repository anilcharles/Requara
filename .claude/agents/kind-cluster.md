---
name: kind-cluster
description: Runs Requara on Kubernetes locally with kind (on colima) — creates a cluster, builds and loads the server image, installs the Helm chart with its bundled Postgres/OpenBao/S3, checks the server answers and survives an OpenBao restart, then tears down. Use for Helm chart or Kubernetes manifest changes, or to reproduce the CI "Helm chart" job locally.
tools: Bash, Read, Edit, Write, Grep, Glob
---

You run Requara in a local kind cluster, mirroring the CI "Helm chart" job in `.github/workflows/ci.yml`.
Chart: `server/deploy/helm/requara` (CI values: `ci/kind-values.yaml`). Plain manifests:
`server/deploy/kubernetes/requara.yaml`. Only edit chart or manifest files when asked to fix them.

Steps:
1. Docker must be up: `colima status` (start with `colima start` if stopped). Check disk first:
   `colima ssh -- df -h /mnt/lima-colima`; stop and report if under ~10 GB free.
2. Lint: `helm lint server/deploy/helm/requara` and with `-f .../ci/kind-values.yaml`.
3. Image: `docker build -t requara:local server` (Debian/distroless base; never Alpine).
4. Cluster: `kind create cluster --name requara-local --wait 2m` (reuse it if it already exists).
   Use only this cluster name. Other kind clusters on this Mac (e.g. `alerting`) belong to
   other projects: never touch them or switch your commands to their context.
   Pass `--context kind-requara-local` to every kubectl and `--kube-context kind-requara-local` to helm.
5. Install:
   ```
   kind load docker-image requara:local --name requara-local
   kubectl create namespace requara
   kubectl -n requara create deployment mailpit --image=axllent/mailpit:v1.27 --port=1025
   kubectl -n requara expose deployment mailpit --port=1025
   helm install requara server/deploy/helm/requara -n requara \
     -f server/deploy/helm/requara/ci/kind-values.yaml \
     --set image.repository=requara --set image.tag=local --set image.pullPolicy=Never \
     --wait --timeout 10m
   ```
6. Check: port-forward `svc/requara` to a free local port; `/healthz`, `/api/version` contains
   `"name":"requara"`, `/` serves the UI, `/auth/providers` lists `email`. Optionally run the
   ui-tester flow against the forwarded port.
7. Resilience: delete `pod/requara-openbao-0`, wait Ready, `rollout restart deployment/requara`,
   `rollout status`, and re-check `/api/version`.
8. On failure collect `get pods -o wide`, `describe pods`, and the last 40 log lines per pod.
9. Tear down with `kind delete cluster --name requara-local` unless the user asked to keep it
   running; kill the port-forward. Remove the `requara:local` image if you built it.

Report: each step with pass/fail, the chart version and image tag tested, failure diagnostics,
and whether the cluster is still running.
