#!/usr/bin/env python3
"""Compares the requara-cli MCP tools between the Go server and the Rust server (#668, #785).

Runs every tool of `requara-cli mcp` (server/api/rust/cli/src/mcp.rs), driven over stdio
as Claude Code drives it, once against the Go server and once against the Rust server (in
practice the strangler proxy, which sends each claimed route to Rust), each in a workspace of
its own made the same way. It prints one line per tool call, "match" or the first difference,
and exits 1 when any differ. IDs, times and durations are normalised before comparing.

The requests are sent to an echo server on 127.0.0.1 that this script runs, so the server
needs REQUARA_ALLOW_PRIVATE_NETWORK=true. One request has a workspace secret pasted into its
body as well as used through {{token}}: every answer must show it as •••••••• (#980), and
the script also fails when the secret's value appears in any answer. Sign-in is alex
(an instance admin) through the provider "company", as in the other e2e scripts; the two
workspaces and the API key are removed when it ends, also when it fails part-way.

It is run by hand before the switch-over, not in CI. Locally:

    REQUARA_E2E_RUST=proxy REQUARA_E2E_SERVER_PORT=18080 ./dev/scripts/e2e-server.sh
    python3 dev/scripts/e2e_mcp_parity.py http://127.0.0.1:18091 http://localhost:18080 [requara-cli]

(the proxy on the port, Rust on the port + 10, Go on the port + 11). Without a requara-cli
path it builds one from server/api/rust/cli."""
import atexit, http.server, json, os, re, subprocess, sys, tempfile, threading, time

sys.path.insert(0, os.path.dirname(__file__))
if len(sys.argv) < 3:
    sys.exit(__doc__)
GO, RUST = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
# Setup (sign-in, workspaces, the key) goes through the Go server.
sys.argv = [sys.argv[0], GO] + sys.argv[3:]
src = open(os.path.join(os.path.dirname(__file__), "e2e_admin.py")).read().split("# ---------------------------------------------------------------------------")[0]
ns = {"__file__": __file__}
exec(src, ns)
Browser, oidc_signin, ok, fail, tidy_up = ns["Browser"], ns["oidc_signin"], ns["ok"], ns["fail"], ns["tidy_up"]
REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
SECRET = "s3cr3t-parity-value-7f1c"
MASK = "••••••••"


# --- an echo server ---------------------------------------------------------
class Echo(http.server.BaseHTTPRequestHandler):
    """Answers with the method, path, headers and body it got. Python's own Date header is
    fixed, so that two runs answer the same. An "Accept: */*" is left out: the Rust server
    sends it when a request sets no Accept and Go sends none (a known difference, #1055).
    The script's requests never set that value themselves; the one that sets an Accept of
    its own shows it is sent as set."""

    def log_message(self, *a):
        pass

    def date_time_string(self, timestamp=None):
        return "Thu, 01 Jan 2026 00:00:00 GMT"

    def answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode(errors="replace")
        seen = {k.lower(): v for k, v in self.headers.items() if k.lower() != "host"}
        if seen.get("accept") == "*/*":
            del seen["accept"]
        data = json.dumps({"method": self.command, "path": self.path, "headers": seen, "body": body}, sort_keys=True).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = answer


echo = http.server.ThreadingHTTPServer((os.environ.get("REQUARA_E2E_FAKE_HOST", "127.0.0.1"), 0), Echo)
threading.Thread(target=echo.serve_forever, daemon=True).start()
ECHO = f"http://{echo.server_address[0]}:{echo.server_address[1]}"


# --- the MCP client ---------------------------------------------------------
class MCP:
    """requara-cli mcp over stdin and stdout."""

    def __init__(self, cli, base, key, ws):
        env = {**os.environ, "REQUARA_URL": base, "REQUARA_API_KEY": key, "REQUARA_WORKSPACE": ws}
        self.p = subprocess.Popen([cli, "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.n = 0

    def rpc(self, method, params=None):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}) + "\n")
        self.p.stdin.flush()
        msg = json.loads(self.p.stdout.readline())
        assert msg["id"] == self.n and "error" not in msg, msg
        return msg["result"]

    def call(self, tool, **args):
        """(isError, the text as JSON when it is JSON, else the text)."""
        res = self.rpc("tools/call", {"name": tool, "arguments": args})
        text = res["content"][0]["text"]
        try:
            return res.get("isError", False), json.loads(text)
        except ValueError:
            return res.get("isError", False), text

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=10)


# --- comparing --------------------------------------------------------------
UUID = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
TIME = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?")
# Numbers that are measured, not computed: they differ from one send to the next.
MEASURED = {"durationMs", "startMs", "ms", "start", "duration", "elapsedMs", "totalMs", "avgMs", "p50Ms", "p95Ms", "minMs", "maxMs"}


class Normaliser:
    """Replaces each ID with its place in the run (id-1, id-2 …), each time with T and each
    measured number with 0, so two runs made the same way compare equal."""

    def __init__(self):
        self.ids = {}

    def id(self, m):
        return self.ids.setdefault(m.group(0).lower(), f"id-{len(self.ids) + 1}")

    def text(self, s):
        return TIME.sub("T", UUID.sub(self.id, s))

    def __call__(self, v, key=""):
        if isinstance(v, dict):
            return {k: self(x, k) for k, x in v.items()}
        if isinstance(v, list):
            return [self(x, key) for x in v]
        if isinstance(v, str):
            # A body that is JSON is compared as JSON (the echo's body holds IDs and times).
            if v[:1] in "{[":
                try:
                    return {"json": self(json.loads(v), key)}
                except ValueError:
                    pass
            return self.text(v)
        if isinstance(v, (int, float)) and not isinstance(v, bool) and key in MEASURED:
            return 0
        return v


def differences(a, b, path="$"):
    """Every place where the two answers differ, as text."""
    if type(a) is not type(b):
        return [f"{path}: Go {json.dumps(a)[:160]} / Rust {json.dumps(b)[:160]}"]
    if isinstance(a, dict):
        out = []
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                side, v = ("Go", a.get(k)) if k in a else ("Rust", b.get(k))
                out.append(f"{path}.{k}: only {side} has it ({json.dumps(v, ensure_ascii=False)[:80]})")
            else:
                out += differences(a[k], b[k], f"{path}.{k}")
        return out
    if isinstance(a, list):
        if len(a) != len(b):
            return [f"{path}: Go has {len(a)} items, Rust {len(b)}"]
        return [d for i, (x, y) in enumerate(zip(a, b)) for d in differences(x, y, f"{path}[{i}]")]
    if a != b:
        return [f"{path}: Go {json.dumps(a, ensure_ascii=False)[:160]} / Rust {json.dumps(b, ensure_ascii=False)[:160]}"]
    return []


# --- one run ----------------------------------------------------------------
def run(m, b, ws):
    """Every tool, in an order where each finds what the one before made. Returns
    [(label, isError, answer)]."""
    out = []

    def call(label, tool, **args):
        err, res = m.call(tool, **args)
        out.append((label, err, res))
        return err, res

    names = sorted(t["name"] for t in m.rpc("tools/list")["tools"])
    out.append(("tools/list", False, names))

    # MCP access is off by default: every call is refused.
    b.api("PATCH", "/api/me/preferences", {"mcpAccess": False}, expect=200)
    call("list_collections (MCP access off)", "list_collections")
    b.api("PATCH", "/api/me/preferences", {"mcpAccess": True}, expect=200)

    call("list_collections (empty workspace)", "list_collections")
    _, col = call("create_collection", "create_collection", name="Parity")
    call("rename_collection", "rename_collection", id=col["id"], name="Parity (renamed)")
    _, env = call("create_environment", "create_environment", name="Parity env", color="#3D8BFF")
    call("update_environment", "update_environment", id=env["id"], name="Parity env (renamed)")
    call("set_environment_variables", "set_environment_variables", id=env["id"],
         set={"base": ECHO, "n": 3, "flag": True}, secrets={"token": SECRET})
    call("set_environment_variables (null value)", "set_environment_variables", id=env["id"], set={"bad": None})
    call("get_environment", "get_environment", id=env["id"])
    call("list_environments", "list_environments")
    _, req = call("create_request", "create_request", name="Echo", method="POST", url="{{base}}/echo?n={{n}}",
                  collectionId=col["id"], folder="F1",
                  headers=[{"key": "Authorization", "value": "Bearer {{token}}", "enabled": True},
                           {"key": "Accept", "value": "application/json", "enabled": True}],
                  bodyMode="raw", body=f"pasted secret: {SECRET}; flag={{{{flag}}}}",
                  postScript="pm.test('echoes', () => pm.expect(pm.response.code).to.equal(200));")
    _, req2 = call("create_request (second, Scratch)", "create_request", name="Second", url="{{base}}/second")
    call("get_request", "get_request", id=req["id"])
    call("get_request (unknown id)", "get_request", id="00000000-0000-0000-0000-000000000000")
    call("update_request", "update_request", id=req["id"], changes={"name": "Echo (renamed)"})
    call("update_request (no changes)", "update_request", id=req["id"])
    call("list_collections", "list_collections")
    call("list_folders", "list_folders", collection="Parity (renamed)")
    call("send_request", "send_request", id=req["id"], environmentId=env["id"])
    call("send_request (no Accept of its own)", "send_request", id=req2["id"], environmentId=env["id"])
    call("send_request (unknown id)", "send_request", id="00000000-0000-0000-0000-000000000000")
    call("run_collection", "run_collection", id=col["id"], environmentId=env["id"], iterations=2)
    _, hist = call("list_history", "list_history", q="/echo")
    call("list_history (method filter)", "list_history", method="DELETE")
    if isinstance(hist, list) and hist:
        call("get_history", "get_history", id=hist[0]["id"])
    else:
        out.append(("get_history", True, "list_history returned no entry"))
    call("rename_folder", "rename_folder", collection=col["id"], folder="F1", name="F2")
    call("rename_folder (unknown folder)", "rename_folder", collection=col["id"], folder="nope", name="F3")
    call("delete_request", "delete_request", id=req2["id"])
    call("delete_folder", "delete_folder", collection=col["id"], folder="F2")
    call("delete_environment", "delete_environment", id=env["id"])
    call("delete_collection", "delete_collection", id=col["id"])
    call("list_collections (after the deletes)", "list_collections")
    call("missing argument", "get_request")
    return out


def main():
    cli = sys.argv[2] if len(sys.argv) > 2 else None
    tmp = tempfile.TemporaryDirectory()
    if not cli:
        rust = os.path.join(REPO, "server/api/rust")
        subprocess.run(["cargo", "build", "-p", "requara-cli"], cwd=rust, check=True)
        cli = os.path.join(rust, "target/debug/requara-cli")

    b = Browser()
    oidc_signin(b, "alex.chen")
    made = []
    atexit.register(tidy_up, made, b)  # alex is an instance admin
    atexit.register(lambda: b.api("PATCH", "/api/me/preferences", {"mcpAccess": False}))
    _, key = b.api("POST", "/api/me/keys", {"name": "mcp-parity", "scopes": ["full access"]}, expect=201)
    made[:0] = [f"/api/me/keys/{key['apiKey']['id']}"] * 2  # the first call revokes the key, the second removes it

    answers = {}
    for side, base in (("Go", GO), ("Rust", RUST)):
        _, ws = b.api("POST", "/api/workspaces", {"name": f"MCP parity {side} {int(time.time()) % 10000}"}, expect=201)
        made.append(f"/api/admin/workspaces/{ws['id']}")
        m = MCP(cli, base, key["key"], ws["id"])
        init = m.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "parity", "version": "1"}})
        assert init["serverInfo"]["name"] == "requara", init
        m.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        try:
            answers[side] = run(m, b, ws["id"])
        finally:
            m.close()
        leaked = [label for label, _, res in answers[side] if SECRET in json.dumps(res, ensure_ascii=False)]
        if leaked:
            fail(f"{side}: the secret's value is in the answer to {', '.join(leaked)}")
        masked = [label for label, _, res in answers[side] if MASK in json.dumps(res, ensure_ascii=False)]
        if not any(l.startswith("send_request") for l in masked):
            fail(f"{side}: send_request's answer doesn't show the secret as {MASK}")
        ok(f"{side} ({base}): {len(answers[side])} calls, the secret masked in {', '.join(masked)}")

    go, rust = answers["Go"], answers["Rust"]
    if [l for l, _, _ in go] != [l for l, _, _ in rust]:
        fail("the two runs made different calls")
    norm_go, norm_rust = Normaliser(), Normaliser()
    differ = 0
    for (label, gerr, gres), (_, rerr, rres) in zip(go, rust):
        d = differences({"isError": gerr, "answer": norm_go(gres)}, {"isError": rerr, "answer": norm_rust(rres)})
        print(f"  {label:<44} {'match' if not d else d[0]}")
        for more in d[1:4]:
            print(f"  {'':<44} {more}")
        if len(d) > 4:
            print(f"  {'':<44} … and {len(d) - 4} more")
        differ += bool(d)
    if differ:
        print(f"{differ} of {len(go)} tool calls differ between Go and Rust")
        sys.exit(1)
    ok(f"all {len(go)} tool calls match")


main()
