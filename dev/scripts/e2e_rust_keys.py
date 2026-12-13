#!/usr/bin/env python3
"""End-to-end check (#782, part of #668) that the Rust server's sessions and API key routes
(GET/DELETE /api/me/sessions, DELETE /api/me/sessions/{id}, GET/POST /api/me/keys, DELETE
/api/me/keys/{id}) answer as the Go server does, on the same database.

It signs in on the Go server, sends each call to the Go server and, through
dev/scripts/strangler_proxy.py, to the Rust server (examples/keys_server.rs), and compares status
and body with ids, times and the new key itself left out. Audit rows written by each are read
from the Go audit API and compared. It starts the Rust server and the proxy itself and stops them
at the end. Run it with the other scripts:

    ./dev/scripts/e2e-server.sh            # in one terminal
    python3 dev/scripts/e2e_rust_keys.py http://127.0.0.1:18080 [http://localhost:8025]
"""
import atexit, json, os, re, secrets, subprocess, sys, time, urllib.parse, urllib.request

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
DB_URL = os.environ.get("REQUARA_E2E_DATABASE_URL", f"postgres://requara:requara@127.0.0.1:5433/requara_e2e_{PORT}")
RUST_PORT, PROXY_PORT = 18091, 18089
PROXY = f"http://127.0.0.1:{PROXY_PORT}"
procs = []
atexit.register(lambda: [p.terminate() for p in procs])

step("start the Rust server and the proxy")
rust_dir = os.path.join(REPO, "server/api/rust")
subprocess.run(["cargo", "build", "--example", "keys_server"], cwd=rust_dir, check=True)
procs.append(subprocess.Popen([os.path.join(rust_dir, "target/debug/examples/keys_server"), DB_URL, f"127.0.0.1:{RUST_PORT}"]))
claims = os.path.join(os.environ.get("TMPDIR", "/tmp"), f"rust-keys-claims-{os.getpid()}.json")
json.dump([{"method": m, "path": p} for m, p in [
    ("GET", "/api/me/sessions"), ("DELETE", "/api/me/sessions"), ("DELETE", "/api/me/sessions/{id}"),
    ("GET", "/api/me/keys"), ("POST", "/api/me/keys"), ("DELETE", "/api/me/keys/{id}")]], open(claims, "w"))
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
    fail("the proxy or the Rust server did not come up")
ok("proxy and Rust server answer")

step("sign in on the Go server")
b = Browser()
email = f"rustkeys-{secrets.token_hex(3)}@example.com"
made = [user_path(f"email:{email}")]
atexit.register(tidy_up, made)
(res, _), _ = email_signin(b, email)
if res[0] not in (302, 303):
    fail(f"email sign-in: {res[0]} {res[2][:200]!r}")
_, ws = b.api("POST", "/api/workspaces", {"name": f"Rust keys {secrets.token_hex(2)}"}, expect=201)
made.insert(0, f"/api/admin/workspaces/{ws['id']}")
H = {"X-Workspace": ws["id"], "X-Requested-With": "requara"}
cookie_of = lambda br: next(c.value for c in br.jar if c.name == "requara_session")
mine = {"Cookie": "requara_session=" + cookie_of(b), **H}
rb = Browser()


def raw(base, method, path, headers, body=None):
    data = json.dumps(body).encode() if body is not None else None
    h = dict(headers)
    if data is not None:
        h["Content-Type"] = "application/json"
    st, rh, out = rb.raw(method, base + path, data, h)
    return st, out, rh


def both(method, path, headers, body=None):
    g = raw(BACKEND, method, path, headers, body)
    r = raw(PROXY, method, path, headers, body)
    if r[2].get("X-Requara-Upstream") != "rust":
        fail(f"{method} {path} did not go to the Rust server")
    return g, r


UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
TIME = re.compile(r"\d{4}-\d{2}-\d{2}T[\d:.]+(Z|[+-]\d{2}:\d{2})")
KEY = re.compile(r"rk_live_[0-9A-Za-z]{32}")
HEX = re.compile(r"[0-9a-f]{64}")


def norm(out):
    t = out.decode()
    return TIME.sub("<time>", UUID.sub("<uuid>", HEX.sub("<hex>", KEY.sub("<key>", t))))


def same(label, method, path, headers, body=None, want=None):
    g, r = both(method, path, headers, body)
    if g[0] != r[0] or norm(g[1]) != norm(r[1]) or (want and g[0] != want):
        fail(f"{label}: go {g[0]} {g[1][:300]!r}, rust {r[0]} {r[1][:300]!r}")
    ok(f"{label}: both {g[0]} {norm(g[1]).strip()[:90]}")
    return g, r


step("reads are the same")
b.api("POST", "/api/me/keys", {"name": "seed", "scopes": ["full access"]}, expect=201)
same("list sessions", "GET", "/api/me/sessions", mine, want=200)
same("list keys", "GET", "/api/me/keys", mine, want=200)
g, r = both("GET", "/api/me/sessions", mine)
if g[1] != r[1]:
    fail("the session list differs byte for byte")
g, r = both("GET", "/api/me/keys", mine)
if g[1] != r[1]:
    fail("the key list differs byte for byte")
ok("lists are identical byte for byte, times included")

step("an API key is refused the same way")
_, full = b.api("POST", "/api/me/keys", {"name": "full", "scopes": ["full access"]}, expect=201)
kh = {"Authorization": "Bearer " + full["key"], **H}
for m, p in [("GET", "/api/me/sessions"), ("DELETE", "/api/me/sessions"), ("DELETE", "/api/me/sessions/abc"),
             ("GET", "/api/me/keys"), ("POST", "/api/me/keys"), ("DELETE", "/api/me/keys/abc")]:
    same(f"key on {m} {p}", m, p, kh, want=403)

step("creating a key")
for label, body in [("no name", {"name": " ", "scopes": ["full access"]}), ("no scopes", {"name": "a"}),
                    ("unknown scope", {"name": "a", "scopes": ["environments:delete"]})]:  # a wrong JSON type is worded by Go's decoder: known difference
    same(label, "POST", "/api/me/keys", mine, body, want=400)
made_keys = {}
for who, base in (("go", BACKEND), ("rust", PROXY)):
    st, out, _ = raw(base, "POST", "/api/me/keys", mine, {"name": f"{who}-key", "scopes": ["collections:read", "runs:write"], "expiresInDays": 3})
    if st != 201:
        fail(f"{who} create: {st} {out[:200]!r}")
    made_keys[who] = json.loads(out)
g, r = made_keys["go"], made_keys["rust"]
if list(g) != list(r) or list(g["apiKey"]) != list(r["apiKey"]):
    fail(f"key order differs: {list(g)} {list(g['apiKey'])} vs {list(r)} {list(r['apiKey'])}")
for f in ("scopes",):
    if g["apiKey"][f] != r["apiKey"][f]:
        fail(f"{f} differs")
if len(g["key"]) != len(r["key"]) or g["apiKey"]["prefix"] != g["key"][:12] or r["apiKey"]["prefix"] != r["key"][:12]:
    fail("key shape differs")
ok("both answer 201 with {apiKey, key}, the same fields in the same order and the same scopes")
for who, k in made_keys.items():
    st = raw(BACKEND, "GET", "/api/me", {"Authorization": "Bearer " + k["key"], **H})[0]
    if st != 200:
        fail(f"the key made by {who} is refused by Go: {st}")
    ok(f"the key made by {who} is accepted by Go")

step("revoking keys")
for who, k in made_keys.items():
    kid = k["apiKey"]["id"]
    base = BACKEND if who == "go" else PROXY
    s1 = raw(base, "DELETE", f"/api/me/keys/{kid}", mine)[0]
    _, lst = b.api("GET", "/api/me/keys", expect=200)
    marked = next((x for x in lst if x["id"] == kid), None)
    if s1 != 204 or not marked or not marked["revokedAt"]:
        fail(f"{who}: first delete should mark the key revoked ({s1}, {marked})")
    s2 = raw(base, "DELETE", f"/api/me/keys/{kid}", mine)[0]
    _, lst = b.api("GET", "/api/me/keys", expect=200)
    if s2 != 204 or any(x["id"] == kid for x in lst):
        fail(f"{who}: second delete should remove the key")
    ok(f"{who}: delete marks an active key, deletes a revoked one, both 204")
same("an unknown id", "DELETE", "/api/me/keys/not-a-key", mine, want=204)

step("ending sessions")
others = []
for who, base in (("go", BACKEND), ("rust", PROXY)):
    extra = []
    for _ in range(2):
        br = Browser()
        (res, _), _ = email_signin(br, email)
        extra.append(cookie_of(br))
    one = __import__("hashlib").sha256(extra[0].encode()).hexdigest()
    st = raw(base, "DELETE", f"/api/me/sessions/{one}", mine)[0]
    st2, out, _ = raw(base, "DELETE", "/api/me/sessions", mine)
    if st != 204 or st2 != 200:
        fail(f"{who}: delete one {st}, delete others {st2} {out!r}")
    others.append(json.loads(out))
if others[0] != others[1]:
    fail(f"signedOut counts differ: {others}")
ok(f"delete one and delete the others: same answers ({others[0]})")
same("sessions left", "GET", "/api/me/sessions", mine, want=200)

step("audit rows")
time.sleep(1)
admin = Browser()
oidc_signin(admin, "alex.chen")


def rows(action):
    _, got = admin.api("GET", f"/api/admin/audit?action={action}&actor={urllib.parse.quote(email)}&limit=50", expect=200)
    return got["items"]


def shape(e):
    out = {k: e[k] for k in ("actorKind", "actorId", "actorLabel", "action", "outcome", "targetType", "workspaceId", "ip", "userAgent")}
    out["targetId"] = "<id>" if e["targetType"] == "api_key" else e["targetId"]
    out["targetLabel"] = e["targetLabel"].replace("go-", "<who>-").replace("rust-", "<who>-")
    out["details"] = e["details"]
    return json.dumps(out, sort_keys=True)


for action in ("api_key.created", "api_key.revoked", "session.revoked"):
    got = [shape(e) for e in rows(action)]
    named = [s for s in got if '"api_key.created"' not in s or "<who>-key" in s]
    if action == "api_key.created":
        named = [s for s in got if "<who>-key" in s]
    # Go and Rust each wrote the same rows: the set of shapes has one member, seen twice.
    if len(set(named)) != 1 or len(named) < 2:
        fail(f"{action}: Go and Rust rows differ or are missing: {sorted(set(named))}")
    ok(f"{action}: {len(named)} rows, one shape for Go and Rust")
print("passed")
