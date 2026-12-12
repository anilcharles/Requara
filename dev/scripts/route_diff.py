#!/usr/bin/env python3
"""Parity check for the strangler rewrite (#668): sends each route of the Go
route list (server/api/rust/parity/routes.json) to the Go server and to the
Rust server, and compares the answers: status, the headers that matter
(content type, cache control, the names of Set-Cookie), and the body with IDs
and timestamps normalised.

A route the Rust server does not claim (server/api/rust/parity/claims.json) is
reported as "missing", not as a failure, until its phase is merged. A claimed
route that differs from Go fails the run (exit 1).

The web UI is checked too: the paths in server/api/rust/parity/static_paths.json
(and, with --static-dir, every file of the build) must answer the same on both
servers. Both must be started with REQUARA_STATIC_DIR set to the same build.

  python3 dev/scripts/route_diff.py --go http://localhost:8080 --rust http://localhost:8090
  python3 dev/scripts/route_diff.py --go ... --rust ... --static-dir server/web/dist
"""

import argparse
import hashlib
import http.client
import json
import re
import sys
from pathlib import Path
from urllib.parse import quote, urlsplit

REPO = Path(__file__).resolve().parents[2]
PARITY = REPO / "server/api/rust/parity"

# Stands in for every path parameter and wildcard of a route.
SAMPLE = "parity-sample"
KEEP_HEADERS = [
    "content-type", "cache-control", "x-content-type-options", "location",
    "accept-ranges", "content-range", "content-encoding", "vary", "content-length",
]
UUID = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
TIME = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?")


def concrete(path):
    """The path with every {param} and * replaced by SAMPLE."""
    return re.sub(r"\{[^}]*\}|\*", SAMPLE, path)


def normalise(text):
    return TIME.sub("<time>", UUID.sub("<uuid>", text))


def body_key(body):
    """Text bodies are compared with IDs and timestamps normalised; any other bytes (wasm, png, woff2)
    are compared by length and sha256 of the raw bytes, so invalid UTF-8 cannot hide a difference."""
    try:
        return normalise(body.decode("utf-8"))
    except UnicodeDecodeError:
        return {"binary-sha256": hashlib.sha256(body).hexdigest(), "length": len(body)}


def send(base, method, path, timeout=15, extra=None):
    """One request. Returns status, the kept headers, the Set-Cookie names and the normalised body."""
    u = urlsplit(base)
    conn_class = http.client.HTTPSConnection if u.scheme == "https" else http.client.HTTPConnection
    conn = conn_class(u.hostname, u.port, timeout=timeout)
    try:
        headers = {"Accept": "application/json", **(extra or {})}
        conn.request(method, path, headers=headers)
        resp = conn.getresponse()
        body = resp.read() if method != "HEAD" else b""
        headers = {k.lower(): v for k, v in resp.getheaders()}
        cookies = sorted({c.split("=", 1)[0].strip() for c in resp.msg.get_all("Set-Cookie") or []})
        return {
            "status": resp.status,
            "headers": {k: headers[k] for k in KEEP_HEADERS if k in headers},
            "set-cookie": cookies,
            "body": body_key(body),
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


def static_list(spec_path, build_dir):
    """(method, path) of the web UI checks: the listed paths, and every file of build_dir.
    Raises ValueError when build_dir is missing or holds no files, so nothing is silently skipped."""
    with open(spec_path, encoding="utf-8") as f:
        spec = json.load(f)
    out = [(p["method"], p["path"]) for p in spec["paths"]]
    if build_dir:
        root = Path(build_dir)
        if not root.is_dir():
            raise ValueError(f"--static-dir {build_dir} does not exist (build the web UI first)")
        files = sorted(p for p in root.rglob("*") if p.is_file())
        if not files:
            raise ValueError(f"--static-dir {build_dir} holds no files (build the web UI first)")
        for f in files:
            out.append(("GET", "/" + quote(f.relative_to(root).as_posix())))
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--go", default="http://localhost:8080", help="the Go server")
    ap.add_argument("--rust", default="http://localhost:8090", help="the Rust server")
    ap.add_argument("--routes", default=str(PARITY / "routes.json"))
    ap.add_argument("--claims", default=str(PARITY / "claims.json"))
    ap.add_argument("--static", default=str(PARITY / "static_paths.json"), help="the web UI paths to compare")
    ap.add_argument("--static-dir", help="also compare every file of this web build (the one both servers serve)")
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

    def check(label, method, path, extra=None):
        """Compares one request on both servers; returns True when they match."""
        try:
            go = send(args.go, method, path, extra=extra)
            rust = send(args.rust, method, path, extra=extra)
        except (OSError, http.client.HTTPException) as e:
            print(f"diff    {label}  (connection: {e})")
            return False
        field = compare(go, rust)
        if field is None:
            print(f"match   {label}")
            return True
        print(f"diff    {label}  ({field}: go={go[field]!r} rust={rust[field]!r})"[:400])
        return False

    failed = 0
    counts = {"match": 0, "diff": 0, "missing": 0}
    for r in routes:
        key = (r["method"], r["path"])
        label = f"{r['method']:<6} {r['path']}"
        if key not in claimed:
            counts["missing"] += 1
            print(f"missing {label}")
            continue
        if check(label, r["method"], concrete(r["path"])):
            counts["match"] += 1
        else:
            failed += 1
            counts["diff"] += 1

    print(f"\n{counts['match']} match, {counts['diff']} diff, {counts['missing']} missing (not ported yet)")

    print("\nweb UI:")
    try:
        static = static_list(args.static, args.static_dir)
    except ValueError as e:
        print(str(e), file=sys.stderr)
        return 2
    web = {"match": 0, "diff": 0}
    for method, path in static:
        # The core module ships precompressed: a client that takes gzip gets the .gz copy, so check both.
        variants = [(f"{method:<6} {path}", None)]
        if method == "GET" and path.startswith("/core/"):
            variants.append((f"{method:<6} {path} (gzip)", {"Accept-Encoding": "gzip"}))
        for label, extra in variants:
            if check(label, method, path, extra):
                web["match"] += 1
            else:
                failed += 1
                web["diff"] += 1
    print(f"{web['match']} match, {web['diff']} diff")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
