#!/usr/bin/env bash
# The steps of CI's "Helm chart" job, one per call so the workflow shows each
# on its own. They use the current kubectl context (the job's throwaway kind
# cluster "requara") and the namespace "requara".
#
#   kind-e2e.sh stack     the namespace, Mailpit, Keycloak and the test pod
#                         (ci/e2e-stack.yaml); returns at once, they start
#                         while the image is built
#   kind-e2e.sh install   load the image requara:ci and install the chart
#   kind-e2e.sh answers   the server answers through its Service
#   kind-e2e.sh openbao   OpenBao unseals itself after a restart
#   kind-e2e.sh e2e       dev/scripts/e2e_admin.py, e2e_parity.py and
#                         e2e_collections.py, run in the pod "e2e"
#   kind-e2e.sh debug     pods and their logs, for a failed run
#
# The scripts run inside the namespace: the server is http://requara (the
# chart's "url"), Keycloak http://keycloak:8080, Mailpit http://mailpit:8025,
# and the fakes e2e_parity.py starts listen on the pod's own address.
set -euo pipefail

CLUSTER=${KIND_CLUSTER:-requara}
NS=requara
here=$(cd "$(dirname "$0")" && pwd)
chart=$(dirname "$here")
repo=$(cd "$here/../../../../.." && pwd)
k() { kubectl -n "$NS" "$@"; }

case ${1:-} in
stack)
  kubectl create namespace "$NS"
  # One client secret per run, shared by Keycloak's realm and the chart's Secret
  # (install reads it from there). It is not written to any file.
  secret=$(openssl rand -hex 24)
  k create secret generic requara-oidc --from-literal=REQUARA_AUTH_COMPANY_CLIENT_SECRET="$secret"
  REQUARA_E2E_CLIENT_SECRET=$secret python3 "$here/e2e-realm.py" "$repo/dev/infra/keycloak/acme-realm.json" http://requara |
    k create configmap keycloak-realm --from-file=acme-realm.json=/dev/stdin
  k apply -f "$here/e2e-stack.yaml"
  ;;

install)
  kind load docker-image requara:ci --name "$CLUSTER"
  # The server reads Keycloak's metadata when it starts, so Keycloak first.
  start=$SECONDS
  k rollout status deployment/mailpit --timeout=5m
  k rollout status deployment/keycloak --timeout=8m
  echo "== waited $((SECONDS - start))s more for Mailpit and Keycloak"
  start=$SECONDS
  helm install requara "$chart" -n "$NS" -f "$here/kind-values.yaml" \
    --set auth.existingSecret=requara-oidc \
    --set image.repository=requara --set image.tag=ci --set image.pullPolicy=Never \
    --wait --timeout 10m
  echo "== chart installed in $((SECONDS - start))s"
  k wait --for=condition=Ready pod/e2e --timeout=3m
  ;;

answers)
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
  # The StatefulSet creates the pod a moment after helm returns; deleting it
  # before it exists fails with NotFound (run 47939510161). Wait for it first.
  for _ in $(seq 1 60); do k get pod requara-openbao-0 >/dev/null 2>&1 && break; sleep 2; done
  k delete pod requara-openbao-0 --wait=true
  k wait --for=condition=Ready pod/requara-openbao-0 --timeout=180s
  k rollout restart deployment/requara
  k rollout status deployment/requara --timeout=180s
  ;;

e2e)
  # requara-cli for the pod (Linux, the node's architecture), for e2e_collections.py.
  out=$(mktemp -d)
  trap 'rm -rf "$out"' EXIT
  arch=$(kubectl get nodes -o jsonpath='{.items[0].status.nodeInfo.architecture}')
  docker run --rm --platform "linux/$arch" -v "$repo/server/api/rust:/src:ro" -v "$out:/out" -w /src rust:1.100-slim-bookworm \
    sh -c 'cargo build --locked -p requara-cli --target-dir /tmp/target && cp /tmp/target/debug/requara-cli /out/'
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
  k describe pods | tail -n 120 || true
  for p in $(k get pods -o name); do echo "== $p"; k logs "$p" --tail=40 --all-containers || true; done
  ;;

*)
  echo "usage: $0 stack|install|answers|openbao|e2e|debug" >&2
  exit 2
  ;;
esac
