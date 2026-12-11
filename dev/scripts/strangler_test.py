#!/usr/bin/env python3
"""Unit checks for route_diff.py and strangler_proxy.py (no servers needed).

  python3 dev/scripts/strangler_test.py
"""

import io
import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import route_diff  # noqa: E402
import strangler_proxy  # noqa: E402


class RouteDiff(unittest.TestCase):
    def test_params_and_wildcards_are_filled(self):
        self.assertEqual(route_diff.concrete("/api/requests/{id}/send"), "/api/requests/parity-sample/send")
        self.assertEqual(route_diff.concrete("/mock/{slug}/*"), "/mock/parity-sample/parity-sample")

    def test_ids_and_times_are_normalised(self):
        text = '{"id":"6f1c2a4e-2b7d-4c1a-9e0f-1a2b3c4d5e6f","at":"2026-12-11T09:08:07.123Z"}'
        self.assertEqual(route_diff.normalise(text), '{"id":"<uuid>","at":"<time>"}')

    def test_compare_names_the_first_difference(self):
        a = {"status": 200, "headers": {}, "set-cookie": [], "body": "ok"}
        self.assertIsNone(route_diff.compare(a, dict(a)))
        self.assertEqual(route_diff.compare(a, {**a, "body": "no"}), "body")
        self.assertEqual(route_diff.compare(a, {**a, "status": 404}), "status")


class Strangler(unittest.TestCase):
    ROUTES = {
        ("GET", "/healthz"),
        ("GET", "/api/me"),
        ("GET", "/api/requests/{id}"),
        ("GET", "/api/requests/export"),
        ("POST", "/api/requests/{id}/send"),
        ("GET", "/mock/{slug}/*"),
    }
    CLAIMED = {("GET", "/healthz"), ("GET", "/api/requests/{id}"), ("GET", "/mock/{slug}/*")}

    def choose(self, method, path):
        return strangler_proxy.choose(method, path, self.CLAIMED, self.ROUTES)

    def test_claimed_routes_go_to_rust_and_the_rest_to_go(self):
        self.assertEqual(self.choose("GET", "/healthz"), "rust")
        self.assertEqual(self.choose("GET", "/healthz?x=1"), "rust")
        self.assertEqual(self.choose("POST", "/healthz"), "go", "claims are by method")
        self.assertEqual(self.choose("HEAD", "/healthz"), "go")
        self.assertEqual(self.choose("GET", "/api/me"), "go")
        self.assertEqual(self.choose("GET", "/nowhere"), "go")

    def test_claims_are_route_patterns(self):
        self.assertEqual(self.choose("GET", "/api/requests/6f1c2a4e-2b7d-4c1a-9e0f-1a2b3c4d5e6f"), "rust")
        self.assertEqual(self.choose("GET", "/api/requests/abc?x=1"), "rust")
        self.assertEqual(self.choose("GET", "/api/requests/export"), "go", "a fixed segment wins over {id}, as in chi")
        self.assertEqual(self.choose("GET", "/api/requests/"), "go", "{id} needs a value")
        self.assertEqual(self.choose("GET", "/api/requests/a/b"), "go")
        self.assertEqual(self.choose("POST", "/api/requests/abc/send"), "go")
        self.assertEqual(self.choose("GET", "/mock/shop/v1/items"), "rust", "* takes the rest")
        self.assertEqual(self.choose("GET", "/mock/shop/"), "rust", "* may be empty")
        self.assertEqual(self.choose("GET", "/mock/shop"), "go")

    def test_the_web_ui_goes_to_rust_only_when_rust_serves_it(self):
        self.assertEqual(strangler_proxy.choose("GET", "/apis/123", self.CLAIMED, self.ROUTES), "go")
        self.assertEqual(strangler_proxy.choose("GET", "/apis/123", self.CLAIMED, self.ROUTES, True), "rust")
        self.assertEqual(strangler_proxy.choose("HEAD", "/", self.CLAIMED, self.ROUTES, True), "rust")
        self.assertEqual(strangler_proxy.choose("POST", "/", self.CLAIMED, self.ROUTES, True), "go")

    def test_api_paths_are_never_the_web_ui(self):
        choose = lambda m, p: strangler_proxy.choose(m, p, self.CLAIMED, self.ROUTES, True)
        self.assertEqual(choose("GET", "/api/me"), "go", "a route of another method is still an API path")
        self.assertEqual(choose("GET", "/api/requests/abc/send"), "go")
        self.assertEqual(choose("GET", "/mock/shop/v1"), "rust", "the mock route is claimed")
        self.assertEqual(choose("GET", "/api/me/"), "rust", "a trailing slash is not the route")

    def test_chunked_and_plain_bodies_are_read(self):
        class H:
            def __init__(self, headers, raw):
                self.headers = headers
                self.rfile = io.BytesIO(raw)

        plain = H({"Content-Length": "5"}, b"hello world")
        self.assertEqual(strangler_proxy.read_body(plain), b"hello")
        chunked = H({"Transfer-Encoding": "chunked"}, b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n")
        self.assertEqual(strangler_proxy.read_body(chunked), b"hello world")


if __name__ == "__main__":
    unittest.main()
