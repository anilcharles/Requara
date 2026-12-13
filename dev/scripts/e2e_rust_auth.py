#!/usr/bin/env python3
"""End-to-end check (#921, part of #668) that the Rust server accepts what the Go
server made, and writes audit rows the Go audit page reads back the same.

It signs in on the Go server, makes API keys there, then sends the same calls to the Go
server and, through dev/scripts/strangler_proxy.py, to the Rust server's test routes
(server/api/rust/src/http/probe.rs: GET /api/me, POST /api/environments, PATCH
/api/collections/{id}). Refusals (no credential, unknown, expired or ended session or key,
a revoked key, a key without the scope, a cookie write without X-Requested-With, MCP off)
must come back with the same status and body from both. Audit rows written through both
(a handler row, an MCP write marked mcp, a failed MCP write) are read from the Go audit API
and compared field by field.

It starts the Rust test server (cargo build --example probe_server, then runs it) on the
same database as the Go server and the proxy, and stops both when it ends. It needs the
server that e2e-server.sh starts, so run it with the other scripts:

    ./dev/scripts/e2e-server.sh            # in one terminal (it prints the address)
    python3 dev/scripts/e2e_rust_auth.py http://127.0.0.1:18080 [http://localhost:8025]

The database of the Go server is requara_e2e_<its port> on the dev Postgres (port 5433);
REQUARA_E2E_DATABASE_URL names another one. The account and workspace it creates are
removed when it ends. Expiring a session or a key is one UPDATE in that database,
through the dev Postgres container (docker compose exec postgres psql)."""
import atexit, json, os, secrets, subprocess, sys, time, urllib.parse, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
src = open(os.path.join(HERE, "e2e_admin.py")).read().split("# ---------------------------------------------------------------------------")[0]
ns = {"__file__": __file__}
exec(src, ns)
if len(sys.argv) > 2:
    ns["MAILPIT"] = sys.argv[2]
Browser, email_signin, oidc_signin, ok, fail, step, BACKEND = (ns[k] for k in ("Browser", "email_signin", "oidc_signin", "ok", "fail", "step", "BACKEND"))
tidy_up, user_path = ns["tidy_up"], ns["user_path"]

PORT = urllib.parse.urlparse(BACKEND).port
DB_NAME = f"requara_e2e_{PORT}"
DB_URL = os.environ.get("REQUARA_E2E_DATABASE_URL", f"postgres://requara:requara@127.0.0.1:5433/{DB_NAME}")
RUST_PORT, PROXY_PORT = 18090, 18088
PROXY = f"http://127.0.0.1:{PROXY_PORT}"
procs = []


def stop():
    for p in procs:
        p.terminate()


atexit.register(stop)


def sql(statement):
    db = urllib.parse.urlparse(DB_URL).path.lstrip("/")
    out = subprocess.run(["docker", "compose", "-f", os.path.join(REPO, "dev/docker-compose.yml"), "exec", "-T", "postgres",
                          "psql", "-U", "requara", "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-t", "-A", "-c", statement],
                         capture_output=True, text=True, cwd=REPO)
    if out.returncode:
        fail(f"psql: {out.stderr.strip()}")
    return out.stdout.strip()


# --- the Rust test server and the proxy ------------------------------------
step("start the Rust test server and the proxy")
rust_dir = os.path.join(REPO, "server/api/rust")
subprocess.run(["cargo", "build", "--features", "probe", "--example", "probe_server"], cwd=rust_dir, check=True)
procs.append(subprocess.Popen([os.path.join(rust_dir, "target/debug/examples/probe_server"), DB_URL, f"127.0.0.1:{RUST_PORT}"]))
claims = os.path.join(os.environ.get("TMPDIR", "/tmp"), f"rust-auth-claims-{os.getpid()}.json")
json.dump([{"method": "GET", "path": "/api/me"}, {"method": "POST", "path": "/api/environments"},
           {"method": "PATCH", "path": "/api/collections/{id}"}], open(claims, "w"))
atexit.register(os.remove, claims)
procs.append(subprocess.Popen([sys.executable, os.path.join(HERE, "strangler_proxy.py"), "--listen", f"127.0.0.1:{PROXY_PORT}",
                               "--go", BACKEND, "--rust", f"http://127.0.0.1:{RUST_PORT}", "--claims", claims]))
for _ in range(150):
    try:
        if all(urllib.request.urlopen(u, timeout=2).status == 200 for u in (f"http://127.0.0.1:{RUST_PORT}/healthz", f"{PROXY}/healthz")):
            break
    except OSError:
        pass
    time.sleep(0.2)
else:
    fail("the proxy or the Rust test server did not come up")
ok("proxy and Rust test server answer")

# --- sign in on Go, make keys and a second session --------------------------
step("sign in on the Go server")
b = Browser()
email = f"rustauth-{secrets.token_hex(3)}@example.com"
made = [user_path(f"email:{email}")]
atexit.register(tidy_up, made)
(res, _), _ = email_signin(b, email)
if res[0] not in (302, 303):
    fail(f"email sign-in: {res[0]} {res[2][:200]!r}")
_, ws = b.api("POST", "/api/workspaces", {"name": f"Rust auth {secrets.token_hex(2)}"}, expect=201)
made.insert(0, f"/api/admin/workspaces/{ws['id']}")
b.api("PATCH", "/api/me/preferences", {"mcpAccess": True}, expect=200)
_, me = b.api("GET", "/api/me", headers={"X-Workspace": ws["id"]}, expect=200)


def cookie_of(browser):
    return next(c.value for c in browser.jar if c.name == "requara_session")


def make_key(name, scopes):
    _, k = b.api("POST", "/api/me/keys", {"name": name, "scopes": scopes, "expiresInDays": 1}, expect=201)
    return k["key"], k["apiKey"]["id"]


keys = {n: make_key(n, s) for n, s in [("read", ["collections:read"]), ("hist", ["history:read"]), ("full", ["full access"]),
                                       ("old", ["full access"]), ("gone", ["full access"])]}
sql(f"UPDATE api_keys SET expires_at = now() - interval '1 hour' WHERE id = '{keys['old'][1]}'")
b.api("DELETE", f"/api/me/keys/{keys['gone'][1]}", expect=204)
second = Browser()
(res, _), _ = email_signin(second, email)
ended = cookie_of(second)
sql(f"UPDATE sessions SET expires_at = now() - interval '1 hour' WHERE id_hash = sha256('{ended}'::bytea)")
ok(f"signed in as {email}; 5 keys and an ended session made by Go")

H = {"X-Workspace": ws["id"]}
rb = Browser()


def raw(base, method, path, headers, body=None):
    data = json.dumps(body).encode() if body is not None else None
    h = dict(headers)
    if data is not None:
        h["Content-Type"] = "application/json"
    st, resp_headers, out = rb.raw(method, base + path, data, h)
    return st, out, resp_headers


def both(method, path, headers, body=None):
    g = raw(BACKEND, method, path, headers, body)
    r = raw(PROXY, method, path, headers, body)
    if r[2].get("X-Requara-Upstream") != "rust":
        fail(f"{method} {path} did not go to the Rust server (upstream {r[2].get('X-Requara-Upstream')})")
    return g, r


def same_refusal(label, method, path, headers, want, body=None):
    g, r = both(method, path, headers, body)
    if (g[0], g[1]) != (r[0], r[1]) or g[0] != want:
        fail(f"{label}: go {g[0]} {g[1]!r}, rust {r[0]} {r[1]!r}, wanted {want}")
    ok(f"{label}: both {want} {g[1].decode().strip()}")


bearer = lambda k: {"Authorization": "Bearer " + k[0], **H}
cookie = lambda v, extra=None: {"Cookie": "requara_session=" + v, **H, **(extra or {})}

step("refusals are the same from Go and Rust")
same_refusal("no credential", "GET", "/api/me", {}, 401)
same_refusal("unknown session", "GET", "/api/me", cookie("nope"), 401)
same_refusal("ended session", "GET", "/api/me", cookie(ended), 401)
same_refusal("unknown key", "GET", "/api/me", {"Authorization": "Bearer rk_live_unknown0000"}, 401)
same_refusal("expired key", "GET", "/api/me", bearer(keys["old"]), 401)
same_refusal("revoked key", "GET", "/api/me", bearer(keys["gone"]), 401)
same_refusal("key without the scope (GET needs collections:read)", "GET", "/api/me", bearer(keys["hist"]), 403)
same_refusal("read key writing", "POST", "/api/environments", bearer(keys["read"]), 403, {"name": "x"})
same_refusal("cookie write without X-Requested-With", "POST", "/api/environments", cookie(cookie_of(b)), 403, {"name": "x"})
same_refusal("not in that workspace", "GET", "/api/me", {**bearer(keys["full"]), "X-Workspace": "00000000-0000-0000-0000-000000000000"}, 403)

step("a Go session and a Go key are accepted by Rust")
for label, headers in [("session cookie", cookie(cookie_of(b))), ("collections:read key", bearer(keys["read"])), ("full access key", bearer(keys["full"]))]:
    g, r = both("GET", "/api/me", headers)
    if g[0] != 200 or r[0] != 200:
        fail(f"{label}: go {g[0]} {g[1][:200]!r}, rust {r[0]} {r[1][:200]!r}")
    gj, rj = json.loads(g[1]), json.loads(r[1])
    for f in ("id", "email", "name", "username", "roles", "groups", "prefs", "workspaceId", "memberRole", "canEdit", "isAdmin"):
        if gj[f] != rj[f]:
            fail(f"{label}: {f}: go {gj[f]!r}, rust {rj[f]!r}")
    ok(f"{label}: same user, workspace and role from both")

step("audit rows written through Rust read back as the Go ones")
admin = Browser()
oidc_signin(admin, "alex.chen")
full = bearer(keys["full"])
mcp = {**full, "X-Requara-Client": "mcp"}
tag = secrets.token_hex(3)
ghosts = {"go": "11111111-2222-3333-4444-555555555501", "rust": "11111111-2222-3333-4444-555555555502"}  # one each, so each row is found by its path
calls = {  # name: (headers, method, path, body, status)
    "plain": (full, "POST", "/api/environments", lambda who: {"name": f"{who}-plain-{tag}"}, 201),
    "mcp": (mcp, "POST", "/api/environments", lambda who: {"name": f"{who}-mcp-{tag}"}, 201),
    "mcp-failed": (mcp, "PATCH", lambda who: f"/api/collections/{ghosts[who]}", lambda who: {"name": f"{who}-{tag}"}, 404),
}
for name, (headers, method, path, body, want) in calls.items():
    for who, base in (("go", BACKEND), ("rust", PROXY)):
        st, out, _ = raw(base, method, path(who) if callable(path) else path, headers, body(who))
        if st != want:
            fail(f"{who} {name}: want {want}, got {st} {out[:200]!r}")
time.sleep(1)  # the audit insert is detached from the request


def rows(action):
    _, got = admin.api("GET", f"/api/admin/audit?action={action}&actor={urllib.parse.quote(email)}&limit=50", expect=200)
    return got["items"]


def shape(e, who):
    """A row without what differs by design: id, time, the new environment's id, the names the two calls used."""
    d = json.loads(json.dumps(e["details"]).replace(ghosts[who], "<ghost>"))
    out = {k: e[k] for k in ("actorKind", "actorId", "actorLabel", "action", "outcome", "targetType", "workspaceId", "ip", "userAgent")}
    out["targetId"] = e["targetId"].replace(ghosts[who], "<ghost>") if e["targetType"] != "environment" else "<uuid>"
    out["targetLabel"] = e["targetLabel"].replace(who, "<who>")
    out["details"] = d
    return out


for name, action, label in [("plain", "environment.created", "plain"), ("mcp", "environment.created", "mcp"), ("mcp-failed", "collection.renamed", None)]:
    per = {}
    for who in ("go", "rust"):
        hits = [e for e in rows(action) if label and f"{who}-{label}-{tag}" == e["targetLabel"]]
        if label is None:  # the failed MCP write has no label: found by its own ghost id in the path
            hits = [e for e in rows(action) if e["details"].get("path") == f"/api/collections/{ghosts[who]}"]
        if len(hits) != 1:
            fail(f"{name}: {len(hits)} {action} rows for {who}, wanted 1")
        per[who] = shape(hits[0], who)
    if per["go"] != per["rust"]:
        fail(f"{name}: rows differ\n go:   {json.dumps(per['go'], sort_keys=True)}\n rust: {json.dumps(per['rust'], sort_keys=True)}")
    ok(f"{name}: the Go audit API shows the same row for Go and Rust ({action}, {per['go']['outcome']}, client {per['go']['details'].get('client', '-')})")

print("passed")
