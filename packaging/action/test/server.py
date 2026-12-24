#!/usr/bin/env python3
"""Stands in for a Requara server in .github/workflows/action.yml: the calls requara-cli makes
for a run, and the redirect the action reads the server's version from.

    python server.py PORT VERSION"""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT, VERSION = int(sys.argv[1]), sys.argv[2]
KEY = "rk_live_action_test"
COLLECTIONS = [{"id": "c1", "name": "Orders API", "kind": "collection"},
               {"id": "c2", "name": "-broken one", "kind": "collection"}]


class Handler(BaseHTTPRequestHandler):
    def reply(self, status, body=None, headers=()):
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def authorized(self):
        if self.headers.get("Authorization") == f"Bearer {KEY}":
            return True
        self.reply(401, {"error": "wrong API key"})
        return False

    def do_HEAD(self):
        file = "requara-cli-checksums.txt"
        if self.path != f"/api/downloads/{file}":
            return self.reply(404)
        url = f"https://github.com/anilcharles/Requara/releases/download/server-v{VERSION}/{file}"
        self.reply(302, headers=[("Location", url)])

    def do_GET(self):
        if not self.authorized():
            return
        if self.path == "/api/collections":
            return self.reply(200, COLLECTIONS)
        if self.path == "/api/environments":
            return self.reply(200, {"items": [{"id": "e1", "name": "Staging"}]})
        self.reply(404, {"error": "not found"})

    def do_POST(self):
        if not self.authorized():
            return
        sent = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        ran = self.path.split("/")[3]
        if ran == "c1" and (sent.get("environmentId") != "e1" or len(sent.get("data", [])) != 2):
            return self.reply(400, {"error": f"environment or data missing: {sent}"})
        passed = ran == "c1"
        result = {"name": "Get order", "method": "GET", "url": "https://api.test/orders/1",
                  "status": 200 if passed else 404, "durationMs": 12,
                  "tests": [{"name": "status is 200", "pass": passed,
                             "error": "" if passed else "expected 404 to equal 200"}]}
        self.reply(200, {"iterations": [{"iteration": 1, "results": [result]}],
                         "passed": int(passed), "failed": int(not passed), "errors": 0, "durationMs": 12})


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
