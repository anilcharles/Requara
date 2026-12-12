#!/usr/bin/env python3
"""Prints the Keycloak realm for CI's end-to-end run: the development realm
(dev/infra/keycloak/acme-realm.json, same people and groups) with what the
install in the kind cluster adds: the server's own address as a redirect URI,
and the SAML client behind the provider "corp". The web client's secret comes
from REQUARA_E2E_CLIENT_SECRET (the realm file has none).

    REQUARA_E2E_CLIENT_SECRET=... python3 e2e-realm.py path/to/acme-realm.json http://requara > acme-realm.json"""
import json, os, sys

realm = json.load(open(sys.argv[1]))
url = sys.argv[2].rstrip("/")

web = next(c for c in realm["clients"] if c["clientId"] == "requara-web")
if os.environ.get("REQUARA_E2E_CLIENT_SECRET"):
    web["secret"] = os.environ["REQUARA_E2E_CLIENT_SECRET"]
# dev/scripts/e2e-server.sh passes a web UI's address here, which can be one
# the development realm already allows (http://localhost:5173 to 5179).
for key, value in (("redirectUris", url + "/auth/callback"), ("webOrigins", url)):
    if value not in web[key]:
        web[key].append(value)

acs = url + "/auth/saml/corp/acs"


def attribute(name, mapper, **config):
    return {"name": name, "protocol": "saml", "protocolMapper": mapper,
            "config": {"attribute.name": name, "attribute.nameformat": "Basic", **config}}


realm["clients"].append({
    # Requara's entity ID is its metadata address.
    "clientId": url + "/auth/saml/corp/metadata",
    "name": "Requara (SAML)",
    "protocol": "saml",
    "enabled": True,
    "redirectUris": [acs],
    "frontchannelLogout": True,
    "fullScopeAllowed": False,
    "defaultClientScopes": [],
    "attributes": {
        "saml_assertion_consumer_url_post": acs,
        "saml.force.post.binding": "true",
        "saml.authnstatement": "true",
        "saml.server.signature": "true",
        "saml.assertion.signature": "true",
        "saml.signature.algorithm": "RSA_SHA256",
        "saml.client.signature": "false",   # Requara doesn't sign its requests here
        "saml.encrypt": "false",
        "saml_name_id_format": "username",  # the account becomes corp:<username>
        "saml_force_name_id_format": "true",
    },
    "protocolMappers": [
        attribute("email", "saml-user-property-mapper", **{"user.attribute": "email"}),
        attribute("givenName", "saml-user-property-mapper", **{"user.attribute": "firstName"}),
        attribute("sn", "saml-user-property-mapper", **{"user.attribute": "lastName"}),
        attribute("groups", "saml-group-membership-mapper", **{"single": "true", "full.path": "false"}),
    ],
})
json.dump(realm, sys.stdout, indent=2)
