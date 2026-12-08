#!/usr/bin/env python3
"""End-to-end test of the Postman-style features on a team workspace:
collections with variables/auth/scripts, Postman import/export, cURL import,
form-data, examples, cookies, the run endpoint, monitors, requara-cli and its
MCP server (requara-cli mcp, driven over stdio like Claude Code does).
Needs a running server (dev/scripts/e2e_admin.py's setup; locally
dev/scripts/e2e-server.sh starts one) and internet access from it
(postman-echo.com). The workspace and API key it creates are removed when it
ends, also when it fails part-way.

    python3 dev/scripts/e2e_collections.py [http://localhost:8080] [path/to/requara-cli]"""
import atexit, base64, collections, json, os, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(__file__))
src = open(os.path.join(os.path.dirname(__file__), "e2e_admin.py")).read().split("# ---------------------------------------------------------------------------")[0]
ns = {"__file__": __file__}
exec(src, ns)
Browser, oidc_signin, ok, fail, tidy_up = ns["Browser"], ns["oidc_signin"], ns["ok"], ns["fail"], ns["tidy_up"]
BACKEND = ns["BACKEND"]
CLI = sys.argv[2] if len(sys.argv) > 2 else None
ECHO = "https://postman-echo.com"

b = Browser()
oidc_signin(b, "alex.chen")
_, ws = b.api("POST", "/api/workspaces", {"name": f"Postman e2e {int(time.time()) % 10000}"}, expect=201)
made = [f"/api/admin/workspaces/{ws['id']}"]
atexit.register(tidy_up, made, b)  # alex is an instance admin
H = {"X-Workspace": ws["id"]}
api = lambda m, p, body=None, expect=None: b.api(m, p, body, headers=H, expect=expect)
ok(f"fresh team workspace {ws['name']}")

print("collections: variables, auth and scripts are inherited")
_, col = api("POST", "/api/collections", {"name": "Echo"}, expect=201)
api("PUT", f"/api/collections/{col['id']}/settings", {
    "name": "Echo", "description": "postman-echo",
    "variables": [{"key": "base", "value": ECHO, "enabled": True}, {"key": "who", "value": "collection", "enabled": True}],
    "auth": {"type": "bearer", "token": "{{token}}"},
    "preScript": "pm.variables.set('token', 'tok-from-collection-script')",
    "postScript": "pm.test('collection test: answered', () => pm.expect(pm.response.code).to.be.below(400));",
}, expect=200)
_, req = api("POST", "/api/requests", {"name": "Get", "method": "GET", "url": "{{base}}/get", "collectionId": col["id"],
                                       "params": [{"key": "who", "value": "{{who}}", "enabled": True}],
                                       "postScript": "pm.test('echoes', () => pm.expect(pm.response.json().args.who).to.equal(pm.variables.get('who')));"}, expect=201)
_, sent = api("POST", f"/api/requests/{req['id']}/send", {}, expect=200)
res = sent["result"]
echo = json.loads(res["body"])
assert res["status"] == 200 and echo["headers"]["authorization"] == "Bearer tok-from-collection-script", echo["headers"]
assert echo["args"]["who"] == "collection", echo["args"]
assert [t["pass"] for t in res["tests"]] == [True, True], res["tests"]
ok("collection variable, bearer auth set by the collection's pre-request script, and both test scripts")
_, sent = api("POST", f"/api/requests/{req['id']}/send", {"data": {"who": "iteration-data"}}, expect=200)
assert json.loads(sent["result"]["body"])["args"]["who"] == "iteration-data"
ok("runner iteration data overrides collection variables")

print("more auth and body types")
_, r2 = api("POST", "/api/requests", {"name": "Upload", "method": "POST", "url": "{{base}}/post", "collectionId": col["id"], "folder": "Bodies",
                                      "bodyMode": "form-data", "auth": {"type": "basic", "username": "ana", "password": "pw"},
                                      "formData": [{"key": "title", "value": "{{who}}", "type": "text", "enabled": True},
                                                   {"key": "doc", "type": "file", "fileName": "hello.txt", "contentType": "text/plain",
                                                    "value": base64.b64encode(b"hello file").decode(), "enabled": True}]}, expect=201)
_, sent = api("POST", f"/api/requests/{r2['id']}/send", {}, expect=200)
echo = json.loads(sent["result"]["body"])
assert echo["form"]["title"] == "collection" and "hello.txt" in echo["files"] and echo["headers"]["authorization"].startswith("Basic "), echo
ok("multipart form-data with a file, and basic auth overriding the collection's")
_, r3 = api("POST", "/api/requests", {"name": "Digest", "method": "GET", "url": "{{base}}/digest-auth", "collectionId": col["id"], "folder": "Auth",
                                      "auth": {"type": "digest", "username": "postman", "password": "password"}}, expect=201)
_, sent = api("POST", f"/api/requests/{r3['id']}/send", {}, expect=200)
assert sent["result"]["status"] == 200, sent["result"]
ok("HTTP Digest auth against postman-echo")

print("cookies")
_, r4 = api("POST", "/api/requests", {"name": "Set cookie", "method": "GET", "url": "{{base}}/cookies/set?flavor=oat", "collectionId": col["id"], "folder": "Cookies",
                                      "settings": {"followRedirects": False}}, expect=201)
api("POST", f"/api/requests/{r4['id']}/send", {}, expect=200)
_, jar = api("GET", "/api/cookies", expect=200)
assert any(c["name"] == "flavor" and c["value"] == "oat" for c in jar), jar
_, r5 = api("POST", "/api/requests", {"name": "Read cookies", "method": "GET", "url": "{{base}}/cookies", "collectionId": col["id"], "folder": "Cookies"}, expect=201)
_, sent = api("POST", f"/api/requests/{r5['id']}/send", {}, expect=200)
assert json.loads(sent["result"]["body"])["cookies"].get("flavor") == "oat", sent["result"]["body"]
api("DELETE", "/api/cookies?name=flavor", expect=204)
ok("Set-Cookie kept and sent back to the same site; cookie deleted")

print("examples")
api("POST", f"/api/requests/{req['id']}/examples", {"name": "OK", "status": 200, "headers": [{"key": "Content-Type", "value": "application/json", "enabled": True}], "body": "{\"ok\":true}"}, expect=201)
_, exs = api("GET", f"/api/requests/{req['id']}/examples", expect=200)
assert exs[0]["name"] == "OK"
ok("saved an example")

print("export, Postman import, cURL import")
st, h, exported = b.raw("GET", f"{BACKEND}/api/collections/{col['id']}/export", headers=H)
pm = json.loads(exported)
assert st == 200 and pm["info"]["schema"].endswith("v2.1.0/collection.json") and pm["auth"]["type"] == "bearer", pm["info"]
names = [i["name"] for i in pm["item"]]
assert "Get" in names and "Bodies" in names, names
ok(f"exported as Postman v2.1: {names}")
pm["info"]["name"] = "Echo (imported)"
_, imp = api("POST", "/api/collections/import", {"format": "postman", "data": json.dumps(pm)}, expect=201)
assert imp["requests"] == 5, imp
_, cols = api("GET", "/api/collections", expect=200)
imported = next(c for c in cols if c["id"] == imp["id"])
ok(f"re-imported: {imported['name']} with folders {[f['name'] for f in imported['folders']]}")
_, cu = api("POST", "/api/collections/import", {"format": "curl", "collectionId": col["id"],
                                                 "data": f"curl -X POST '{ECHO}/post?src=curl' -H 'X-Trace: 1' --json '{{\"a\": 1}}'"}, expect=201)
_, d = api("GET", f"/api/requests/{cu['requestId']}", expect=200)
assert d["method"] == "POST" and d["bodyMode"] == "json" and d["params"][0]["key"] == "src", d
ok("cURL command became a request")

print("collection run (what requara-cli uses)")
_, run = api("POST", f"/api/collections/{imp['id']}/run", {"iterations": 2, "data": [{"who": "row-1"}, {"who": "row-2"}]}, expect=200)
assert len(run["iterations"]) == 2 and run["errors"] == 0, json.dumps(run)[:500]
whos = [json.loads(json.dumps(it["data"]))["who"] for it in run["iterations"]]
assert whos == ["row-1", "row-2"], whos
ok(f"2 iterations with data rows: {run['passed']} passed, {run['failed']} failed, {run['errors']} errors")

print("monitors")
_, mon = api("POST", "/api/monitors", {"name": "Echo health", "target": col["id"], "intervalMin": 60}, expect=201)
_, mrun = api("POST", f"/api/monitors/{mon['id']}/run", {}, expect=200)
assert mrun["requests"] >= 5 and mrun["passed"] >= 2, mrun
_, runs = api("GET", f"/api/monitors/{mon['id']}/runs", expect=200)
_, mons = api("GET", "/api/monitors", expect=200)
assert len(runs) == 1 and mons[0]["lastPassed"] == mrun["passed"], (runs, mons)
ok(f"monitor ran: {mrun['passed']} passed, {mrun['failed']} failed, {mrun['errors']} errors")

print("API key scopes are independent")
kb = Browser()  # no session cookie: the key alone decides
_, envx = api("POST", "/api/environments", {"name": "Scopes e2e"}, expect=201)
for name, scopes in (("only-collections-read", ["collections:read"]), ("only-collections-write", ["collections:write"]),
                     ("only-env-read", ["environments:read"]), ("only-env-write", ["environments:write"]),
                     ("only-history-read", ["history:read"])):
    _, k = b.api("POST", "/api/me/keys", {"name": name, "scopes": scopes}, expect=201)
    made[:0] = [f"/api/me/keys/{k['apiKey']['id']}"] * 2
    kh = {"X-Workspace": ws["id"], "Authorization": "Bearer " + k["key"]}
    for m, path, body, needs, good in (
        ("GET", "/api/environments", None, "environments:read", 200),
        ("GET", f"/api/environments/{envx['id']}/variables", None, "environments:read", 200),
        ("POST", "/api/environments", {"name": f"By {name}"}, "environments:write", 201),
        ("PUT", f"/api/environments/{envx['id']}/variables", [{"key": "k", "value": "v", "enabled": True}], "environments:write", 200),
        ("GET", "/api/history", None, "history:read", 200),
    ):
        kb.api(m, path, body, headers=kh, expect=good if scopes == [needs] else 403)
ok("each of collections:*, environments:* and history:read reaches only its own calls (403 otherwise)")

if CLI:
    print("requara-cli")
    _, key = b.api("POST", "/api/me/keys", {"name": "ci", "scopes": ["collections:read", "runs:write"]}, expect=201)
    made[:0] = [f"/api/me/keys/{key['apiKey']['id']}"] * 2  # the first call revokes the key, the second removes it
    with tempfile.TemporaryDirectory() as d:
        csv = os.path.join(d, "data.csv")
        open(csv, "w").write("who\nci-1\nci-2\nci-3\n")
        out = os.path.join(d, "junit.xml")
        env = {**os.environ, "REQUARA_URL": BACKEND, "REQUARA_API_KEY": key["key"], "REQUARA_WORKSPACE": ws["id"]}
        p = subprocess.run([CLI, "run", "Echo (imported)", "--data", csv, "--reporter", "junit", "--out", out], env=env, capture_output=True, text=True, timeout=600)
        print("    " + p.stdout.strip().splitlines()[-1])
        xml = open(out).read()
        assert p.returncode == 0, (p.returncode, p.stdout[-800:], p.stderr)
        assert xml.count("<testsuite ") == 15 and "failures=\"0\"" in xml, xml[:400]
        bad = subprocess.run([CLI, "run", "Nope"], env=env, capture_output=True, text=True)
        assert bad.returncode == 2 and "no collection" in bad.stderr, bad.stderr
    ok("CLI ran 3 data rows, wrote JUnit, exit code 0; unknown collection exits 2")

    print("requara-cli mcp")

    class MCP:
        """A minimal MCP client: JSON-RPC over the server's stdin and stdout."""
        def __init__(self, key):
            env = {**os.environ, "REQUARA_URL": BACKEND, "REQUARA_API_KEY": key, "REQUARA_WORKSPACE": ws["id"]}
            self.p = subprocess.Popen([CLI, "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
            self.n = 0
        def rpc(self, method, params=None):
            self.n += 1
            self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}) + "\n")
            self.p.stdin.flush()
            msg = json.loads(self.p.stdout.readline())
            assert msg["id"] == self.n and "error" not in msg, msg
            return msg["result"]
        def call(self, tool, **args):
            res = self.rpc("tools/call", {"name": tool, "arguments": args})
            text = res["content"][0]["text"]
            return res.get("isError", False), (text if res.get("isError") else json.loads(text))
        def close(self):
            self.p.stdin.close()
            self.p.wait(timeout=10)

    keys = {}
    for name, scopes in (("mcp-full", ["full access"]), ("mcp-read", ["collections:read", "environments:read", "history:read"])):
        _, k = b.api("POST", "/api/me/keys", {"name": name, "scopes": scopes}, expect=201)
        made[:0] = [f"/api/me/keys/{k['apiKey']['id']}"] * 2
        keys[name] = k["key"]
    atexit.register(lambda: b.api("PATCH", "/api/me/preferences", {"mcpAccess": False}))
    _, me = b.api("GET", "/api/me", expect=200)
    assert me["prefs"].get("mcpAccess") in (None, False), me["prefs"]
    b.api("PATCH", "/api/me/preferences", {"mcpAccess": False}, expect=200)

    m = MCP(keys["mcp-full"])
    init = m.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}})
    assert init["serverInfo"]["name"] == "requara", init
    m.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    names = {t["name"] for t in m.rpc("tools/list")["tools"]}
    assert {"list_collections", "create_request", "update_request", "send_request", "run_collection",
            "get_environment", "set_environment_variables", "list_history", "delete_folder"} <= names, names
    ok(f"initialize and tools/list over stdio: {len(names)} tools")

    err, text = m.call("list_collections")
    assert err and "MCP access is off" in text, text
    ok("MCP access off (the default): calls refused with a clear message")

    b.api("PATCH", "/api/me/preferences", {"mcpAccess": True}, expect=200)
    err, made_req = m.call("create_request", name="From MCP", method="GET", url=f"{ECHO}/get?via=mcp", collectionId=col["id"], folder="MCP")
    assert not err, made_req
    _, seen = api("GET", f"/api/requests/{made_req['id']}", expect=200)
    assert seen["name"] == "From MCP" and seen["folder"] == "MCP", seen
    ok("MCP access on: create_request made a request the API shows")
    err, upd = m.call("update_request", id=made_req["id"], changes={"name": "From MCP (renamed)"})
    assert not err and upd["name"] == "From MCP (renamed)" and upd["url"].endswith("via=mcp"), upd
    err, sent = m.call("send_request", id=made_req["id"])
    assert not err and sent["result"]["status"] == 200, sent
    err, folders = m.call("list_folders", collection=col["id"])
    assert not err and {"name": "MCP", "requests": 1} in folders, folders
    err, envd = m.call("create_environment", name="MCP env")
    assert not err, envd
    err, _ = m.call("set_environment_variables", id=envd["id"], set={"host": "h"}, secrets={"token": "s3cr3t-mcp"})
    assert not err
    err, vars_ = m.call("get_environment", id=envd["id"])
    assert not err and {v["key"] for v in vars_} == {"host", "token"} and "s3cr3t-mcp" not in json.dumps(vars_), vars_
    err, _ = m.call("set_environment_variables", id=envd["id"], set={"host": "h2"})
    _, raw = api("GET", f"/api/environments/{envd['id']}/variables", expect=200)
    assert any(v["key"] == "token" and v["kind"] == "secret" and v["hasValue"] for v in raw), raw
    err, hist = m.call("list_history", q="via=mcp")
    assert not err and len(hist) >= 1, hist
    err, _ = m.call("rename_folder", collection=col["id"], folder="MCP", name="MCP2")
    assert not err
    ok("update, send, folders, environment with a secret (name only, kept on later edits), History")

    rm = MCP(keys["mcp-read"])
    rm.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}})
    err, _ = rm.call("list_environments")
    assert not err
    for tool, args in (("create_request", {"name": "x"}), ("delete_request", {"id": made_req["id"]}),
                       ("delete_environment", {"id": envd["id"]}), ("create_collection", {"name": "x"})):
        err, text = rm.call(tool, **args)
        assert err and "scope" in text, (tool, text)
    rm.close()
    ok("read-only key reads, and every write is refused for lack of scope")

    err, _ = m.call("delete_environment", id=envd["id"])
    assert not err
    err, _ = m.call("delete_folder", collection=col["id"], folder="MCP2")
    assert not err
    api("GET", f"/api/requests/{made_req['id']}", expect=404)
    _, audit = b.api("GET", "/api/admin/audit?actor=alex&limit=500", expect=200)
    events = audit["items"] if isinstance(audit, dict) else audit
    counts = collections.Counter((e["action"], e["targetId"]) for e in events
                                 if e.get("details", {}).get("client") == "mcp" and e["workspaceId"] == ws["id"]
                                 and e["targetId"] in (made_req["id"], envd["id"]))
    # One row per call: update_request and rename_folder each update the
    # request, and set_environment_variables ran twice.
    assert counts == {
        ("request.created", made_req["id"]): 1, ("request.updated", made_req["id"]): 2,
        ("request.sent", made_req["id"]): 1, ("request.deleted", made_req["id"]): 1,
        ("environment.created", envd["id"]): 1, ("environment.variables_changed", envd["id"]): 2,
        ("environment.deleted", envd["id"]): 1,
    }, counts
    _, old = b.api("GET", "/api/admin/audit?action=mcp.&limit=500", expect=200)
    old = old["items"] if isinstance(old, dict) else old
    assert not [e for e in old if e["workspaceId"] == ws["id"]], old  # no mcp.* rows any more
    ok("changes are in the audit log as alex, one general row each, marked MCP")

    b.api("PATCH", "/api/me/preferences", {"mcpAccess": False}, expect=200)
    err, text = m.call("list_environments")
    assert err and "MCP access is off" in text, text
    m.close()
    ok("turned off again: refused again")
print("PASS")
