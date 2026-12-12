#!/usr/bin/env python3
"""Dev-only reverse proxy in front of the Go and the Rust server while both run
(#668, the strangler phase). Each request is matched to its route pattern in
server/api/rust/parity/routes.json the way chi picks one (a fixed segment wins
over a {param}, a {param} over a trailing *). When the Rust server claims that
pattern (server/api/rust/parity/claims.json, by method and pattern, such as
GET /api/requests/{id}) the request goes to the Rust server; everything else
goes to the Go server, so the web app and the desktop see one API. The web UI (GET and HEAD
of a path no API route matches) goes to Rust when server/api/rust/parity/static_paths.json
says Rust serves it. The shipped image and the Compose bundle don't use it.

  python3 dev/scripts/strangler_proxy.py --listen 127.0.0.1:8088 \
      --go http://127.0.0.1:8080 --rust http://127.0.0.1:8090

Responses are passed through as they come (Server-Sent Events included): the
proxy answers HTTP/1.0 and closes each connection when the response ends.
"""

import argparse
import http.client
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

REPO = Path(__file__).resolve().parents[2]
HOP_BY_HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailers", "transfer-encoding", "upgrade", "host"}


def rank(pattern, path):
    """How specifically pattern matches path, as chi ranks routes: one number
    per segment (0 fixed, 1 {param}, 2 the trailing *); lower wins. None when
    it doesn't match. A {param} needs a non-empty segment; * takes the rest,
    "/" included, and may be empty."""
    want, got = pattern.split("/"), path.split("/")
    kinds = []
    for i, seg in enumerate(want):
        if seg == "*" and i == len(want) - 1:
            if len(got) < len(want):
                return None
            kinds.append(2)
            return tuple(kinds)
        if i >= len(got):
            return None
        if seg.startswith("{") and seg.endswith("}"):
            if got[i] == "":
                return None
            kinds.append(1)
        elif seg == got[i]:
            kinds.append(0)
        else:
            return None
    return tuple(kinds) if len(got) == len(want) else None


def route_for(method, path, routes):
    """The route pattern chi would answer method and path with, or None."""
    path = path.split("?", 1)[0]
    best = None
    for m, pattern in routes:
        if m != method:
            continue
        r = rank(pattern, path)
        if r is not None and (best is None or r < best[0]):
            best = (r, pattern)
    return best[1] if best else None


def is_api_path(path, routes):
    """Whether any API route matches path, whatever its method."""
    return any(rank(pattern, path.split("?", 1)[0]) is not None for _, pattern in routes)


def choose(method, path, claimed, routes, static=False):
    """The upstream for a request: "rust" when the Rust server claims its route, else "go".
    A GET or HEAD that no API route matches is the web UI: "rust" when static is set."""
    pattern = route_for(method, path, routes)
    if pattern is not None:
        return "rust" if (method, pattern) in claimed else "go"
    if static and method in ("GET", "HEAD") and not is_api_path(path, routes):
        return "rust"
    return "go"


def read_body(handler):
    """The request body, Content-Length or chunked."""
    if "chunked" in handler.headers.get("Transfer-Encoding", "").lower():
        out = b""
        while True:
            size = int(handler.rfile.readline().strip().split(b";")[0], 16)
            if size == 0:
                handler.rfile.readline()
                return out
            out += handler.rfile.read(size)
            handler.rfile.readline()
    length = int(handler.headers.get("Content-Length") or 0)
    return handler.rfile.read(length) if length else b""


class Proxy(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    server_version = "requara-strangler"

    def _forward(self):
        body = read_body(self)
        choice = choose(self.command, self.path, self.server.claimed, self.server.routes, self.server.static)
        target = self.server.rust if choice == "rust" else self.server.go
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP_BY_HOP}
        headers["Host"] = target.netloc
        headers["X-Forwarded-For"] = self.client_address[0]
        conn_class = http.client.HTTPSConnection if target.scheme == "https" else http.client.HTTPConnection
        conn = conn_class(target.hostname, target.port, timeout=600)
        try:
            conn.request(self.command, self.path, body=body or None, headers=headers)
            resp = conn.getresponse()
        except OSError as e:
            conn.close()
            msg = f"upstream {choice} unavailable: {e}\n".encode()
            self.send_response(502)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(msg)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(msg)
            return
        try:
            self.send_response(resp.status, resp.reason)
            for k, v in resp.getheaders():
                if k.lower() not in HOP_BY_HOP:
                    self.send_header(k, v)
            self.send_header("Connection", "close")
            self.send_header("X-Requara-Upstream", choice)
            self.end_headers()
            while True:
                chunk = resp.read1(65536)
                if not chunk:
                    break
                self.wfile.write(chunk)
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass  # the client went away
        finally:
            conn.close()

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_OPTIONS = _forward


def load_routes(path):
    """{(method, path pattern)} from routes.json or claims.json."""
    with open(path, encoding="utf-8") as f:
        return {(c["method"], c["path"]) for c in json.load(f)}


def load_static(path):
    """Whether the Rust server serves the web UI (static_paths.json "claimed")."""
    with open(path, encoding="utf-8") as f:
        return bool(json.load(f).get("claimed"))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--listen", default="127.0.0.1:8088")
    ap.add_argument("--go", default="http://127.0.0.1:8080")
    ap.add_argument("--rust", default="http://127.0.0.1:8090")
    ap.add_argument("--claims", default=str(REPO / "server/api/rust/parity/claims.json"))
    ap.add_argument("--routes", default=str(REPO / "server/api/rust/parity/routes.json"))
    ap.add_argument("--static", default=str(REPO / "server/api/rust/parity/static_paths.json"))
    args = ap.parse_args(argv)
    host, _, port = args.listen.rpartition(":")
    srv = ThreadingHTTPServer((host or "127.0.0.1", int(port)), Proxy)
    srv.go, srv.rust = urlsplit(args.go), urlsplit(args.rust)
    srv.claimed = load_routes(args.claims)
    srv.routes = load_routes(args.routes)
    srv.static = load_static(args.static)
    if srv.static:
        print("web UI: GET and HEAD paths go to rust; start rust with REQUARA_STATIC_DIR set, or they 404", file=sys.stderr, flush=True)
    unknown = sorted(srv.claimed - srv.routes)
    if unknown:
        print(f"claims not in the route list: {unknown}", file=sys.stderr)
        return 2
    print(f"strangler proxy on http://{args.listen}: {len(srv.claimed)} claimed route(s) to rust, the rest to {args.go}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
