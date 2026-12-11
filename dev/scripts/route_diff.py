#!/usr/bin/env python3
"""Parity check for the strangler rewrite (#668): sends each route of the Go
route list (server/api/rust/parity/routes.json) to the Go server and to the
Rust server, and compares the answers: status, the headers that matter
(content type, cache control, the names of Set-Cookie), and the body with IDs
and timestamps normalised.

A route the Rust server does not claim (server/api/rust/parity/claims.json) is
reported as "missing", not as a failure, until its phase is merged. A claimed
route that differs from Go fails the run (exit 1).

  python3 dev/scripts/route_diff.py --go http://localhost:8080 --rust http://localhost:8090
"""

import argparse
import http.client
import json
import re
import sys
from pathlib import Path
from urllib.parse import urlsplit

REPO = Path(__file__).resolve().parents[2]
PARITY = REPO / "server/api/rust/parity"

# Stands in for every path parameter and wildcard of a route.
SAMPLE = "parity-sample"
KEEP_HEADERS = ["content-type", "cache-control", "x-content-type-options", "location"]
UUID = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
TIME = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?")


def concrete(path):
    """The path with every {param} and * replaced by SAMPLE."""
    return re.sub(r"\{[^}]*\}|\*", SAMPLE, path)


def normalise(text):
    return TIME.sub("<time>", UUID.sub("<uuid>", text))


def send(base, method, path, timeout=15):
    """One request. Returns status, the kept headers, the Set-Cookie names and the normalised body."""
    u = urlsplit(base)
    conn_class = http.client.HTTPSConnection if u.scheme == "https" else http.client.HTTPConnection
    conn = conn_class(u.hostname, u.port, timeout=timeout)
    try:
        conn.request(method, path, headers={"Accept": "application/json"})
        resp = conn.getresponse()
        body = resp.read() if method != "HEAD" else b""
        headers = {k.lower(): v for k, v in resp.getheaders()}
        cookies = sorted({c.split("=", 1)[0].strip() for c in resp.msg.get_all("Set-Cookie") or []})
        return {
            "status": resp.status,
            "headers": {k: headers[k] for k in KEEP_HEADERS if k in headers},
            "set-cookie": cookies,
            "body": normalise(body.decode("utf-8", "replace")),
        }
    finally:
        conn.close()


def compare(go, rust):
    """The first field that differs, or None when the answers match."""
    for field in ["status", "headers", "set-cookie", "body"]:
        if go[field] != rust[field]:
            return field
    return None


def load(name):
    with open(PARITY / name, encoding="utf-8") as f:
        return json.load(f)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--go", default="http://localhost:8080", help="the Go server")
    ap.add_argument("--rust", default="http://localhost:8090", help="the Rust server")
    ap.add_argument("--routes", default=str(PARITY / "routes.json"))
    ap.add_argument("--claims", default=str(PARITY / "claims.json"))
    args = ap.parse_args(argv)

    with open(args.routes, encoding="utf-8") as f:
        routes = json.load(f)
    with open(args.claims, encoding="utf-8") as f:
        claims = json.load(f)
    known = {(r["method"], r["path"]) for r in routes}
    claimed = {(c["method"], c["path"]) for c in claims}
    unknown = sorted(claimed - known)
    if unknown:
        print(f"claims not in the route list: {unknown}", file=sys.stderr)
        return 2

    failed = 0
    counts = {"match": 0, "diff": 0, "missing": 0}
    for r in routes:
        key = (r["method"], r["path"])
        label = f"{r['method']:<6} {r['path']}"
        if key not in claimed:
            counts["missing"] += 1
            print(f"missing {label}")
            continue
        path = concrete(r["path"])
        try:
            go = send(args.go, r["method"], path)
            rust = send(args.rust, r["method"], path)
        except OSError as e:
            failed += 1
            counts["diff"] += 1
            print(f"diff    {label}  (connection: {e})")
            continue
        field = compare(go, rust)
        if field is None:
            counts["match"] += 1
            print(f"match   {label}")
        else:
            failed += 1
            counts["diff"] += 1
            print(f"diff    {label}  ({field}: go={go[field]!r} rust={rust[field]!r})"[:400])

    print(f"\n{counts['match']} match, {counts['diff']} diff, {counts['missing']} missing (not ported yet)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
