#!/usr/bin/env bash
# The steps of CI's "Helm chart" job against the kind cluster "requara-ci"
# (dev/scripts/ci-kind-up.sh makes it). One step per call, so the workflow
# shows each on its own, and the same commands run by hand:
#
#   export REQUARA_CI_KUBECONFIG=~/.cache/requara-ci/kubeconfig
#   dev/scripts/ci-kind-up.sh
#   docker build -t requara:ci-local server
#   export REQUARA_CI_RUN=ci-local            # namespace, and the image tag
#   server/deploy/helm/requara/ci/kind-e2e.sh install
#   server/deploy/helm/requara/ci/kind-e2e.sh answers
#   server/deploy/helm/requara/ci/kind-e2e.sh openbao
#   server/deploy/helm/requara/ci/kind-e2e.sh e2e
#   server/deploy/helm/requara/ci/kind-e2e.sh cleanup
#
# install   load the image requara:$REQUARA_CI_RUN, make the namespace, start
#           Mailpit and Keycloak, install the chart
# answers   the server answers through its Service
# openbao   OpenBao unseals itself after a restart
# e2e       dev/scripts/e2e_admin.py, e2e_parity.py and e2e_collections.py,
#           run in a pod in the namespace
# debug     pods and their logs, for a failed run
# usage     memory and disk in use
# cleanup   delete the namespace (and its volumes) and the image tag
#
# Every kubectl, helm and kind call names the cluster, its kubeconfig file and
# its context. Nothing outside the run's namespace and image tag is touched.
set -euo pipefail

CLUSTER=requara-ci
CONTEXT=kind-$CLUSTER
NODE=$CLUSTER-control-plane
RUN_LABEL=requara.dev/ci-run
KCFG=${REQUARA_CI_KUBECONFIG:?set REQUARA_CI_KUBECONFIG to the kubeconfig file ci-kind-up.sh wrote}
NS=${REQUARA_CI_RUN:?set REQUARA_CI_RUN to this run\'s name (ci-...)}
case $NS in ci-*) ;; *) echo "REQUARA_CI_RUN must start with ci-" >&2; exit 2 ;; esac
IMAGE_TAG=$NS
export KUBECONFIG=$KCFG   # also for kind, so nothing falls back to ~/.kube/config

here=$(cd "$(dirname "$0")" && pwd)
chart=$(dirname "$here")
repo=$(cd "$here/../../../../.." && pwd)

kc() { kubectl --kubeconfig "$KCFG" --context "$CONTEXT" "$@"; }
k() { kc -n "$NS" "$@"; }
h() { helm --kubeconfig "$KCFG" --kube-context "$CONTEXT" -n "$NS" "$@"; }

usage() {
  echo "== memory: containers"
  docker stats --no-stream --format '{{.Name}}\t{{.MemUsage}}' | sort
  echo "== memory: pods in $NS (working set, from the kubelet)"
  kc get --raw "/api/v1/nodes/$NODE/proxy/stats/summary" 2>/dev/null | python3 -c '
import json, sys
ns = sys.argv[1]
total = 0
for p in json.load(sys.stdin)["pods"]:
    if p["podRef"]["namespace"] == ns:
        mb = p.get("memory", {}).get("workingSetBytes", 0) / 2**20
        total += mb
        name = p["podRef"]["name"]
        print(f"{name}\t{mb:.0f}MiB")
print(f"total\t{total:.0f}MiB")' "$NS" || true
  echo "== disk: the Docker VM"
  colima ssh -- df -h /mnt/lima-colima || true
}

case ${1:-} in
install)
  kind load docker-image "requara:$IMAGE_TAG" --name "$CLUSTER"
  kc create namespace "$NS"
  kc label namespace "$NS" "$RUN_LABEL=true"
  python3 "$here/e2e-realm.py" "$repo/dev/infra/keycloak/acme-realm.json" http://requara > "${TMPDIR:-/tmp}/$NS-realm.json"
  k create configmap keycloak-realm --from-file=acme-realm.json="${TMPDIR:-/tmp}/$NS-realm.json"
  rm -f "${TMPDIR:-/tmp}/$NS-realm.json"
  k apply -f "$here/e2e-stack.yaml"
  # The server reads Keycloak's metadata when it starts, so Keycloak first.
  k rollout status deployment/mailpit deployment/keycloak --timeout=5m
  h install requara "$chart" -f "$here/kind-values.yaml" \
    --set image.repository=requara --set "image.tag=$IMAGE_TAG" --set image.pullPolicy=Never \
    --wait --timeout 10m
  k wait --for=condition=Ready pod/e2e --timeout=3m
  ;;

answers)
  # A free port on this machine (8080 is the development server's), only for these checks.
  log=$(mktemp)
  k port-forward svc/requara :80 > "$log" 2>&1 &
  pf=$!
  trap 'kill $pf 2>/dev/null || true; rm -f "$log"' EXIT
  port=
  for _ in $(seq 1 30); do
    port=$(sed -n 's/^Forwarding from 127\.0\.0\.1:\([0-9]*\) .*/\1/p' "$log" | head -n 1)
    [ -n "$port" ] && break
    sleep 1
  done
  [ -n "$port" ] || { cat "$log"; exit 1; }
  url=http://127.0.0.1:$port
  for _ in $(seq 1 30); do curl -sf "$url/healthz" >/dev/null && break; sleep 2; done
  version=$(curl -sf "$url/api/version")
  echo "$version"
  echo "$version" | grep -q '"name":"requara"'
  curl -sf -o /dev/null "$url/"
  curl -sf "$url/auth/providers" | grep -q '"id":"email"'
  ;;

openbao)
  k delete pod requara-openbao-0 --wait=true
  k wait --for=condition=Ready pod/requara-openbao-0 --timeout=180s
  k rollout restart deployment/requara
  k rollout status deployment/requara --timeout=180s
  ;;

e2e)
  # requara-cli for the pod (Linux, the node's architecture), for e2e_collections.py.
  out=$(mktemp -d)
  trap 'rm -rf "$out"' EXIT
  arch=$(kc get node "$NODE" -o jsonpath='{.status.nodeInfo.architecture}')
  (cd "$repo/server/api" && CGO_ENABLED=0 GOOS=linux GOARCH="$arch" go build -trimpath -o "$out/requara-cli" ./cmd/requara-cli)
  k exec e2e -- mkdir -p /e2e
  k cp "$repo/dev/scripts" e2e:/e2e/scripts
  k cp "$out/requara-cli" e2e:/e2e/requara-cli
  for script in e2e_admin.py e2e_parity.py e2e_collections.py; do
    echo "== $script"
    start=$SECONDS
    case $script in
      e2e_parity.py) args=(http://requara http://mailpit:8025) ;;
      e2e_collections.py) args=(http://requara /e2e/requara-cli) ;;
      *) args=(http://requara) ;;
    esac
    k exec e2e -- python3 "/e2e/scripts/$script" "${args[@]}"
    echo "== $script passed in $((SECONDS - start))s"
  done
  ;;

debug)
  k get pods -o wide || true
  k describe pods | tail -n 80 || true
  for p in $(k get pods -o name); do echo "== $p"; k logs "$p" --tail=40 --all-containers || true; done
  ;;

usage)
  usage
  ;;

cleanup)
  # The namespace takes its volume claims with it; kind's storage deletes the data.
  kc delete namespace "$NS" --ignore-not-found --wait=true --timeout=5m || true
  docker exec "$NODE" crictl rmi "docker.io/library/requara:$IMAGE_TAG" >/dev/null 2>&1 || true
  docker image rm "requara:$IMAGE_TAG" >/dev/null 2>&1 || true
  ;;

*)
  echo "usage: $0 install|answers|openbao|e2e|debug|usage|cleanup" >&2
  exit 2
  ;;
esac
