#!/usr/bin/env python3
"""Lets the hero server (http://localhost:28080) sign in through the dev Keycloak's "fieldline"
realm: adds its callback, origin and post-logout address to the realm's requara-web client.
Only adds; everything else in the realm stays. Prints the client's secret (a dev realm's, read
from the running Keycloak) for server.sh, which passes it to the server and nowhere else."""
import json, os, sys, urllib.parse, urllib.request

KC = os.environ.get("REQUARA_DEV_KEYCLOAK", "http://localhost:8081").rstrip("/")
USER, PW = os.environ.get("REQUARA_DEV_KEYCLOAK_ADMIN", "admin:admin").split(":", 1)
APP = "http://localhost:28080"


def call(method, path, token=None, body=None, form=None):
    data, h = None, {}
    if form is not None:
        data, h["Content-Type"] = urllib.parse.urlencode(form).encode(), "application/x-www-form-urlencoded"
    elif body is not None:
        data, h["Content-Type"] = json.dumps(body).encode(), "application/json"
    if token:
        h["Authorization"] = "Bearer " + token
    with urllib.request.urlopen(urllib.request.Request(KC + path, data=data, headers=h, method=method), timeout=30) as r:
        raw = r.read()
        return json.loads(raw) if raw else None


tok = call("POST", "/realms/master/protocol/openid-connect/token",
           form={"grant_type": "password", "client_id": "admin-cli", "username": USER, "password": PW})["access_token"]
c = call("GET", "/admin/realms/fieldline/clients?clientId=requara-web", tok)[0]
add = lambda have, v: have + ([v] if v not in have else [])
c["redirectUris"] = add(c.get("redirectUris", []), APP + "/auth/callback")
c["webOrigins"] = add(c.get("webOrigins", []), APP)
attrs = c.setdefault("attributes", {})
attrs["post.logout.redirect.uris"] = "##".join(add([u for u in attrs.get("post.logout.redirect.uris", "").split("##") if u], APP + "/*"))
call("PUT", f"/admin/realms/fieldline/clients/{c['id']}", tok, body=c)
print("fieldline realm: requara-web accepts", APP, file=sys.stderr)
print(call("GET", f"/admin/realms/fieldline/clients/{c['id']}/client-secret", tok)["value"])
