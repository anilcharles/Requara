#!/usr/bin/env python3
"""Dev-only reverse proxy in front of the Go and the Rust server while both run
(#668, the strangler phase). A request for a route the Rust server claims
(server/api/rust/parity/claims.json, by method and path) goes to the Rust
server; everything else goes to the Go server, so the web app and the desktop
see one API. The shipped image and the Compose bundle don't use it.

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


def choose(method, path, claimed):
    """The upstream for a request: "rust" when the Rust server claims it, else "go"."""
    return "rust" if (method, path.split("?", 1)[0]) in claimed else "go"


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
        choice = choose(self.command, self.path, self.server.claimed)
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


def load_claims(path):
    with open(path, encoding="utf-8") as f:
        return {(c["method"], c["path"]) for c in json.load(f)}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--listen", default="127.0.0.1:8088")
    ap.add_argument("--go", default="http://127.0.0.1:8080")
    ap.add_argument("--rust", default="http://127.0.0.1:8090")
    ap.add_argument("--claims", default=str(REPO / "server/api/rust/parity/claims.json"))
    args = ap.parse_args(argv)
    host, _, port = args.listen.rpartition(":")
    srv = ThreadingHTTPServer((host or "127.0.0.1", int(port)), Proxy)
    srv.go, srv.rust = urlsplit(args.go), urlsplit(args.rust)
    srv.claimed = load_claims(args.claims)
    print(f"strangler proxy on http://{args.listen}: {len(srv.claimed)} claimed route(s) to rust, the rest to {args.go}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
