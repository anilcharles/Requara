#!/usr/bin/env python3
"""Lets the web UI sign in on the local ports the dev realm lists, in a Keycloak
that is already running.

Keycloak imports dev/infra/keycloak/acme-realm.json only when the realm doesn't
exist yet, so a change to the file never reaches a Keycloak that has data. This
adds the file's addresses for the client "requara-web" (redirect URIs, web
origins, post-logout redirects) to the running one. It only adds: people,
groups, sessions and addresses added by hand all stay.

    python3 dev/scripts/keycloak-ports.py                        the ports in the realm file (5173-5179)
    python3 dev/scripts/keycloak-ports.py http://localhost:6001  those, and one more address

dev-up.sh runs the first form on every start. Other addresses:
    REQUARA_DEV_KEYCLOAK        Keycloak's address (default http://localhost:8081)
    REQUARA_DEV_KEYCLOAK_ADMIN  its admin as user:password (default admin:admin)"""
import json, os, sys, urllib.error, urllib.parse, urllib.request

REALM_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "infra", "keycloak", "acme-realm.json")
KEYCLOAK = os.environ.get("REQUARA_DEV_KEYCLOAK", "http://localhost:8081").rstrip("/")
ADMIN = os.environ.get("REQUARA_DEV_KEYCLOAK_ADMIN", "admin:admin")
CLIENT = "requara-web"
LOGOUT = "post.logout.redirect.uris"  # one attribute, addresses joined by "##"


def merged(have, want):
    """have, then what's in want and not yet in have; order kept."""
    return list(have) + [v for v in want if v not in have]


def wanted(realm, extra):
    """The addresses the client should allow: the realm file's, plus one set per extra app address."""
    web = next(c for c in realm["clients"] if c["clientId"] == CLIENT)
    redirects, origins = list(web["redirectUris"]), list(web["webOrigins"])
    logouts = [u for u in web.get("attributes", {}).get(LOGOUT, "").split("##") if u]
    for url in extra:
        u = urllib.parse.urlparse(url)
        if u.scheme not in ("http", "https") or not u.netloc or u.path.strip("/") or u.query or u.fragment:
            sys.exit(f"{url}: give the address the UI is opened at, like http://localhost:6001")
        origin = f"{u.scheme}://{u.netloc}"
        redirects, origins, logouts = merged(redirects, [origin + "/auth/callback"]), merged(origins, [origin]), merged(logouts, [origin + "/*"])
    return redirects, origins, logouts


def call(method, path, token=None, body=None, form=None):
    headers, data = {}, None
    if token:
        headers["Authorization"] = "Bearer " + token
    if body is not None:
        data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
    req = urllib.request.Request(KEYCLOAK + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            out = r.read()
    except urllib.error.HTTPError as e:
        sys.exit(f"Keycloak at {KEYCLOAK} answered {e.code} to {method} {path}: {e.read()[:200]!r}")
    except OSError as e:
        sys.exit(f"Keycloak at {KEYCLOAK} can't be reached ({e}): start it with ./dev/scripts/dev-up.sh")
    return json.loads(out) if out else None


def main():
    redirects, origins, logouts = wanted(json.load(open(REALM_FILE)), sys.argv[1:])
    user, _, password = ADMIN.partition(":")
    token = call("POST", "/realms/master/protocol/openid-connect/token",
                 form={"grant_type": "password", "client_id": "admin-cli", "username": user, "password": password})["access_token"]
    found = call("GET", "/admin/realms/acme/clients?clientId=" + CLIENT, token)
    if not found:
        sys.exit(f"the realm acme at {KEYCLOAK} has no client {CLIENT}")
    client = found[0]
    attributes = client.get("attributes") or {}
    have = (client.get("redirectUris") or [], client.get("webOrigins") or [], [u for u in attributes.get(LOGOUT, "").split("##") if u])
    now = (merged(have[0], redirects), merged(have[1], origins), merged(have[2], logouts))
    added = [u for u in now[1] if u not in have[1]]
    if now == tuple(list(h) for h in have):
        print(f"Keycloak already allows sign-in on {', '.join(now[1])}")
        return
    client["redirectUris"], client["webOrigins"] = now[0], now[1]
    client["attributes"] = {**attributes, LOGOUT: "##".join(now[2])}
    call("PUT", f"/admin/realms/acme/clients/{client['id']}", token, body=client)
    print(f"Keycloak now allows sign-in on {', '.join(now[1])}" + (f" (added {', '.join(added)})" if added else ""))


if __name__ == "__main__":
    main()
