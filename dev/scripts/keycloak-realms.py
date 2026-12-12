#!/usr/bin/env python3
"""Adds the dev realms that a running Keycloak doesn't have yet.

Keycloak imports the files in dev/infra/keycloak (--import-realm) only when it
starts, and only realms it doesn't have. So a realm file added later, such as
fieldline-realm.json, never reaches a Keycloak that already has data. This
creates each missing realm from its file through the admin API. A realm that
exists is left as it is: its people, sessions and changes made by hand stay.

    python3 dev/scripts/keycloak-realms.py

It also sets the secret of the ACME realm's requara-web client to the value in
.dev/oidc-web-secret (written by bao-bootstrap.sh), so the tracked realm file
holds no secret. dev-up.sh runs it on every start. Other addresses:
    REQUARA_DEV_KEYCLOAK        Keycloak's address (default http://localhost:8081)
    REQUARA_DEV_KEYCLOAK_ADMIN  its admin as user:password (default admin:admin)"""
import glob, json, os, urllib.error, urllib.parse, urllib.request

FOLDER = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "infra", "keycloak")
KEYCLOAK = os.environ.get("REQUARA_DEV_KEYCLOAK", "http://localhost:8081").rstrip("/")
ADMIN = os.environ.get("REQUARA_DEV_KEYCLOAK_ADMIN", "admin:admin")
SECRET_FILE = os.path.normpath(os.path.join(FOLDER, "..", "..", "..", ".dev", "oidc-web-secret"))


def call(method, path, token=None, body=None, form=None):
    data, headers = None, {}
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    elif body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(KEYCLOAK + path, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=30) as r:
        raw = r.read()
        return json.loads(raw) if raw else None


def sync_web_secret(token):
    """Sets the secret of the ACME realm's requara-web client from SECRET_FILE."""
    if not os.path.exists(SECRET_FILE):
        return
    secret = open(SECRET_FILE).read().strip()
    found = call("GET", "/admin/realms/acme/clients?clientId=requara-web", token)
    if not found:
        return
    client = call("GET", f"/admin/realms/acme/clients/{found[0]['id']}", token)
    if client.get("secret") == secret:
        return
    client["secret"] = secret
    call("PUT", f"/admin/realms/acme/clients/{client['id']}", token, body=client)
    print("Keycloak: set the secret of client 'requara-web' in realm 'acme' from .dev/oidc-web-secret")


def main():
    user, _, password = ADMIN.partition(":")
    token = call("POST", "/realms/master/protocol/openid-connect/token",
                 form={"grant_type": "password", "client_id": "admin-cli", "username": user, "password": password})["access_token"]
    have = {r["realm"] for r in call("GET", "/admin/realms", token)}
    for path in sorted(glob.glob(os.path.join(FOLDER, "*-realm.json"))):
        realm = json.load(open(path))
        name = realm["realm"]
        if name in have:
            continue
        call("POST", "/admin/realms", token, body=realm)
        print(f"Keycloak: added the realm {name!r} from {os.path.basename(path)}")
    if "acme" in have or os.path.exists(os.path.join(FOLDER, "acme-realm.json")):
        sync_web_secret(token)


if __name__ == "__main__":
    try:
        main()
    except urllib.error.URLError as e:
        raise SystemExit(f"keycloak-realms: {KEYCLOAK}: {e}")
