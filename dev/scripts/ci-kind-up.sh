#!/usr/bin/env bash
# Makes sure the kind cluster CI installs the Helm chart into exists and answers.
#
#   dev/scripts/ci-kind-up.sh
#
# The cluster is "requara-ci": one node, kept between runs so its images stay
# cached. Run it as often as you like:
#   - no cluster          -> creates it
#   - cluster answers     -> changes nothing
#   - cluster is there but its API server doesn't answer (colima restarted,
#     for example) -> starts the node again, and recreates the cluster only if
#     that doesn't help
# It also removes what killed runs left behind: per-run namespaces older than
# a few hours and their image tags.
#
# The kubeconfig goes to its own file, never ~/.kube/config, and the machine's
# current context is never read or changed. Every command names this cluster.
# Nothing here touches another cluster or another project's containers.
#
# To start clean:  kind delete cluster --name requara-ci   and run this again.
#
# Settings (environment):
#   REQUARA_CI_KUBECONFIG   kubeconfig file. Default: $RUNNER_TOOL_CACHE/requara-ci/kubeconfig
#                           in CI, else ~/.cache/requara-ci/kubeconfig
#   REQUARA_CI_STALE_HOURS  age after which a leftover run namespace is deleted (default 3)
set -euo pipefail

CLUSTER=requara-ci            # fixed on purpose: this script only ever manages this cluster
CONTEXT=kind-$CLUSTER
NODE=$CLUSTER-control-plane
# A node image built for kind v0.33.0 (from its release notes), pinned by digest.
NODE_IMAGE='kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5'
RUN_LABEL=requara.dev/ci-run  # the Helm job puts this on each run's namespace
STALE_HOURS=${REQUARA_CI_STALE_HOURS:-3}

KCFG=${REQUARA_CI_KUBECONFIG:-${RUNNER_TOOL_CACHE:-$HOME/.cache}/requara-ci/kubeconfig}
mkdir -p "$(dirname "$KCFG")"
# Also for kind itself, so no call can fall back to ~/.kube/config.
export KUBECONFIG=$KCFG

k() { kubectl --kubeconfig "$KCFG" --context "$CONTEXT" "$@"; }
exists() { kind get clusters 2>/dev/null | grep -qx "$CLUSTER"; }
export_kubeconfig() { kind export kubeconfig --name "$CLUSTER" --kubeconfig "$KCFG" >/dev/null 2>&1; }
answers() { # $1 = seconds to keep trying
  local until=$((SECONDS + $1))
  while :; do
    k get --raw /readyz --request-timeout=5s >/dev/null 2>&1 && return 0
    [ "$SECONDS" -ge "$until" ] && return 1
    sleep 3
  done
}
create() {
  echo "creating kind cluster $CLUSTER"
  kind create cluster --name "$CLUSTER" --image "$NODE_IMAGE" --kubeconfig "$KCFG" --wait 180s
}

# Each kind node needs inotify instances, and the Docker VM's default (128) is
# used up by one other cluster: a new node then dies at boot with "Too many
# open files". Raise the limit when it is lower than this; it is never
# lowered, and the setting lasts until colima restarts (then this runs again).
INOTIFY_INSTANCES=512
have=$(colima ssh -- sysctl -n fs.inotify.max_user_instances 2>/dev/null | tr -d '[:space:]' || true)
if [ -n "$have" ] && [ "$have" -lt "$INOTIFY_INSTANCES" ]; then
  colima ssh -- sudo sysctl -w "fs.inotify.max_user_instances=$INOTIFY_INSTANCES" >/dev/null
  echo "Docker VM: raised fs.inotify.max_user_instances from $have to $INOTIFY_INSTANCES"
fi

if ! exists; then
  create
else
  export_kubeconfig || true
  if answers 10; then
    echo "kind cluster $CLUSTER is up"
  else
    echo "kind cluster $CLUSTER doesn't answer; starting its node"
    docker start "$NODE" >/dev/null 2>&1 || true
    export_kubeconfig || true
    if answers 120; then
      echo "kind cluster $CLUSTER is up again"
    else
      echo "still no answer; recreating $CLUSTER"
      kind delete cluster --name "$CLUSTER" --kubeconfig "$KCFG"
      create
    fi
  fi
fi
chmod 600 "$KCFG"
k wait --for=condition=Ready node --all --timeout=120s >/dev/null

# Leftovers of runs that were killed before their own clean-up.
cutoff=$(($(date +%s) - STALE_HOURS * 3600))
k get namespaces -l "$RUN_LABEL" \
  -o go-template='{{range .items}}{{.metadata.name}} {{.metadata.creationTimestamp}}{{"\n"}}{{end}}' |
  while read -r ns created; do
    born=$(python3 -c 'import sys, calendar, time; print(calendar.timegm(time.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")))' "$created")
    if [ "$born" -lt "$cutoff" ]; then
      echo "deleting leftover namespace $ns (created $created)"
      k delete namespace "$ns" --wait=true --timeout=180s || true
    fi
  done
# Image tags are requara:<namespace>; one without its namespace is a leftover.
live=$(k get namespaces -l "$RUN_LABEL" -o go-template='{{range .items}}{{.metadata.name}}{{"\n"}}{{end}}')
docker exec "$NODE" crictl images 2>/dev/null | awk '$1 == "docker.io/library/requara" && $2 ~ /^ci-/ { print $2 }' |
  while read -r tag; do
    if ! printf '%s\n' "$live" | grep -qx "$tag"; then
      echo "removing leftover image requara:$tag"
      docker exec "$NODE" crictl rmi "docker.io/library/requara:$tag" >/dev/null 2>&1 || true
      docker image rm "requara:$tag" >/dev/null 2>&1 || true
    fi
  done

echo "kubeconfig: $KCFG (context $CONTEXT)"
