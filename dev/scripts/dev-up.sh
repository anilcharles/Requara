#!/usr/bin/env bash
# Starts everything Requara needs locally (except the backend and frontend themselves).
set -euo pipefail
cd "$(dirname "$0")/../.."  # repo root: .dev/ lives here
mkdir -p .dev
docker compose -f dev/docker-compose.yml up -d
./dev/scripts/bao-up.sh  # keeps its data in .dev/openbao, so workspace secrets survive a restart
printf "waiting for Keycloak"; until curl -sf http://localhost:8081/realms/acme/.well-known/openid-configuration >/dev/null; do printf .; sleep 2; done; echo
./dev/scripts/bao-bootstrap.sh
echo
echo "Keycloak   http://localhost:8081  (admin/admin; realm acme, user alex.chen / requara-dev)"
echo "OpenBao    http://localhost:8200  (root token: root, or sign in with OIDC; data in .dev/openbao)"
echo "S3         http://localhost:9000  (SeaweedFS; requara / requara-dev-s3)"
echo "Mailpit    http://localhost:8025"
