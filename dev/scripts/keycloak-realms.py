#!/usr/bin/env python3
"""Adds the dev realms that a running Keycloak doesn't have yet.

Keycloak imports the files in dev/infra/keycloak (--import-realm) only when it
starts, and only realms it doesn't have. So a realm file added later, such as
fieldline-realm.json, never reaches a Keycloak that already has data. This
creates each missing realm from its file through the admin API. A realm that
exists is left as it is: its people, sessions and changes made by hand stay.

    python3 dev/scripts/keycloak-realms.py

dev-up.sh runs it on every start. Other addresses:
    REQUARA_DEV_KEYCLOAK        Keycloak's address (default http://localhost:8081)
    REQUARA_DEV_KEYCLOAK_ADMIN  its admin as user:password (default admin:admin)"""
import glob, json, os, urllib.error, urllib.parse, urllib.request

FOLDER = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "infra", "keycloak")
KEYCLOAK = os.environ.get("REQUARA_DEV_KEYCLOAK", "http://localhost:8081").rstrip("/")
ADMIN = os.environ.get("REQUARA_DEV_KEYCLOAK_ADMIN", "admin:admin")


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


if __name__ == "__main__":
    try:
        main()
    except urllib.error.URLError as e:
        raise SystemExit(f"keycloak-realms: {KEYCLOAK}: {e}")
