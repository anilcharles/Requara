#!/usr/bin/env python3
"""End-to-end check (#782, part of #668) of SAML sign-in on the Rust server, against Keycloak: the
same steps e2e_admin.py takes against the Go server for provider "corp". The Rust server runs the
SAML checks in the Go sidecar cmd/spec-tools.

    REQUARA_E2E_RUST=1 ./dev/scripts/e2e-server.sh      # in one terminal: Rust in place of Go
    REQUARA_E2E_KEYCLOAK=http://localhost:18081 python3 dev/scripts/e2e_rust_saml.py http://localhost:18080

Covers: sign-in through Keycloak (browser and desktop, with PKCE), the account that is made, the
same response replayed (refused), a response nobody asked for (refused), and the service provider
metadata. Only routes the Rust server has are used, so this passes where e2e_admin.py cannot."""
import atexit, os, sys, urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
src = open(os.path.join(HERE, "e2e_admin.py")).read().split("# ---------------------------------------------------------------------------")[0]
ns = {"__file__": __file__}
exec(src, ns)
Browser, saml_signin, ok, step, BACKEND = (ns[k] for k in ("Browser", "saml_signin", "ok", "step", "BACKEND"))
desktop_params, desktop_exchange = ns["desktop_params"], ns["desktop_exchange"]

step("SAML (Keycloak)")
jonas = Browser()
kept = []
st, h, body = saml_signin(jonas, "jonas.tan", keep=kept)
assert st == 302 and h["Location"].endswith("/apis"), (st, h, body[:300])
_, me = jonas.api("GET", "/api/me", expect=200)
assert me["email"] == "jonas@acme.dev" and me["id"] == "corp:jonas.tan" and "sre" in me["groups"], me
ok(f"jonas signed in with SAML: id={me['id']} name={me['name']!r} groups={me['groups']}")
replay = Browser()
st, h, _ = replay.raw("POST", f"{BACKEND}/auth/saml/corp/acs", kept[0], {"Content-Type": "application/x-www-form-urlencoded"})
assert st == 302 and "/signin?error=" in h["Location"] and not any(c.name == "requara_session" for c in replay.jar), (st, h)
ok("replaying the same SAML response is refused: " + urllib.parse.unquote_plus(h["Location"].split("error=")[1])[:70])
forged = Browser()
st, h, _ = forged.raw("POST", f"{BACKEND}/auth/saml/corp/acs", b"SAMLResponse=PHNhbWw%2B&RelayState=", {"Content-Type": "application/x-www-form-urlencoded"})
assert st == 302 and "error=" in h["Location"], (st, h)
ok("a response nobody asked for is refused")
pub = Browser()
st, h, md = pub.raw("GET", f"{BACKEND}/auth/saml/corp/metadata")
assert st == 200 and b"AssertionConsumerService" in md and b"/auth/saml/corp/acs" in md, md[:300]
assert h.get("Content-Type") == "application/samlmetadata+xml", h
ok("SP metadata served")

step("SAML from the desktop app")
d = Browser()
verifier, q = desktop_params()
st, h, _ = saml_signin(d, "jonas.tan", q)
token = desktop_exchange(d, h["Location"], verifier)
st, me = d.api("GET", "/api/me", headers={"Authorization": "Bearer " + token}, expect=200)
assert me["email"] == "jonas@acme.dev", me
ok("desktop loopback + PKCE works with SAML")
print("passed")
