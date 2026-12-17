#!/usr/bin/env python3
"""Rehearses the switch of a self-hosted server from Go to Rust and back (#788).

It installs the Compose bundle (server/deploy) as a throwaway stack and, on the same volumes:
  1. runs the Go image and fills it with data through the API;
  2. starts the Rust image, reads everything back and compares it, then writes some more;
  3. starts the Go image again (the rollback) and reads what Rust wrote.
The schema and the two migration tables must stay the same throughout. It also checks, on each
server, what no route comparison can see (dev/scripts/route_diff.py): the prune at start, queued
mail, a monitor that is due, the request log, and a stop while a stream is open.

    python3 dev/scripts/e2e_server_switch.py --to requara-rs:dev
    python3 dev/scripts/e2e_server_switch.py --to requara-rs:dev --allow-missing

  --from IMAGE      the Go image (default ghcr.io/anilcharles/requara:0.3.0)
  --to IMAGE        the Rust image (server/deploy/README.md says how to build it)
  --allow-missing   a route the Rust server has not ported is listed, not a failure
  --port N          the server's port on this machine; Mailpit's is N + 1 (default 18780)
  --keep            leave the stack running at the end, to look around

It touches only its own Compose project, requara-switch-<port>, with its own containers, volumes
and passwords, and removes that project at the start and at the end. Exit 1 when a check failed."""
import argparse
import atexit
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PARITY = REPO / "server/api/rust/parity"

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("--from", dest="old", default="ghcr.io/anilcharles/requara:0.3.0")
ap.add_argument("--to", dest="new", required=True)
ap.add_argument("--port", type=int, default=18780)
ap.add_argument("--allow-missing", action="store_true")
ap.add_argument("--keep", action="store_true")
args = ap.parse_args()
for image in (args.old, args.new):
    if ":" not in image.rsplit("/", 1)[-1]:
        ap.error(f"{image}: give the image with its tag")

PROJECT = f"requara-switch-{args.port}"
URL = f"http://localhost:{args.port}"
MAILPIT = f"http://localhost:{args.port + 1}"
# In the checkout, not in /tmp: Docker on a Mac mounts only folders under the home folder.
BUNDLE = REPO / ".dev" / PROJECT

# The sign-in helpers the end-to-end scripts share.
shared = (REPO / "dev/scripts/e2e_admin.py").read_text().split("# ---------------------------------------------------------------------------")[0]
ns = {"__file__": __file__}
argv, sys.argv = sys.argv, [sys.argv[0], URL]
os.environ["REQUARA_E2E_MAILPIT"] = MAILPIT
exec(shared, ns)
sys.argv = argv
Browser, email_signin = ns["Browser"], ns["email_signin"]

failures, missing = [], set()


def step(name):
    ns["STEP"] = name
    print(f"\n{name}", flush=True)


def check(passed, what, detail=""):
    note = f": {str(detail)[:600]}" if detail and not passed else ""
    print(f"  {'ok  ' if passed else 'FAIL'}  {what}{note}", flush=True)
    if not passed:
        failures.append(f"{ns['STEP']}: {what}")
    return passed


# ----- the stack -----

def docker(*cmd):
    out = subprocess.run(["docker", *cmd], capture_output=True, text=True)
    if out.returncode:
        sys.exit(f"docker {' '.join(cmd)[:200]}: exit {out.returncode}\n{out.stdout[-2000:]}{out.stderr[-2000:]}")
    return out.stdout


def compose(*cmd):
    return docker("compose", "-p", PROJECT, "--project-directory", str(BUNDLE), *cmd)


def use_image(image):
    name, tag = image.rsplit(":", 1)
    env = (BUNDLE / ".env").read_text()
    env = re.sub(r"(?m)^REQUARA_IMAGE=.*$", f"REQUARA_IMAGE={name}", env)
    env = re.sub(r"(?m)^REQUARA_VERSION=.*$", f"REQUARA_VERSION={tag}", env)
    (BUNDLE / ".env").write_text(env)


def install():
    """The bundle as a customer unpacks it, plus Mailpit in an override file."""
    shutil.rmtree(BUNDLE, ignore_errors=True)
    shutil.copytree(REPO / "server/deploy", BUNDLE, ignore=shutil.ignore_patterns("helm", "kubernetes", ".env"))
    (BUNDLE / "admins.txt").write_text(ADMIN + "\n")
    (BUNDLE / ".env").write_text(
        "REQUARA_IMAGE=\nREQUARA_VERSION=\n"
        f"REQUARA_URL={URL}\nREQUARA_PORT={args.port}\nREQUARA_ORG_NAME=Switch rehearsal\n"
        "REQUARA_AUTH_PROVIDERS=email\nREQUARA_ALLOWED_DOMAINS=*\n"
        "REQUARA_ALLOW_PRIVATE_NETWORK=true\nREQUARA_AUDIT_RETENTION_DAYS=30\n"
        "SMTP_ADDR=mailpit:1025\nSMTP_FROM=Requara <no-reply@example.com>\n"
        f"POSTGRES_PASSWORD={secrets.token_hex(24)}\nS3_SECRET_KEY={secrets.token_hex(24)}\n")
    (BUNDLE / "docker-compose.override.yml").write_text(
        "services:\n  mailpit:\n    image: axllent/mailpit:latest\n"
        f"    ports: ['127.0.0.1:{args.port + 1}:8025']\n")
    use_image(args.old)
    atexit.register(clean_up)
    remove()


def remove():
    compose("down", "-v", "--remove-orphans", "--timeout", "10")


def clean_up():
    if args.keep:
        print(f"\nleft running: {URL}, mail at {MAILPIT}; remove it with: docker compose -p {PROJECT} down -v")
        return
    remove()
    shutil.rmtree(BUNDLE, ignore_errors=True)


def container():
    return compose("ps", "-aq", "requara").strip()


def logs():
    out = subprocess.run(["docker", "logs", container()], capture_output=True, text=True)
    return out.stdout + out.stderr


def start(image):
    """Starts the image on the stack's data and waits until it answers."""
    use_image(image)
    began = time.time()
    compose("up", "-d")
    while time.time() - began < 300:
        try:
            with urllib.request.urlopen(URL + "/healthz", timeout=2) as res:
                if res.read() == b"ok":
                    break
        except OSError:
            time.sleep(0.5)
    else:
        sys.exit(f"{image} did not answer /healthz in 5 minutes. Its log:\n{logs()[-4000:]}")
    running = docker("inspect", "-f", "{{.Config.Image}}", container()).strip()
    check(running == image, f"{image} answers after {time.time() - began:.0f} s", f"{running} is running")
    with urllib.request.urlopen(URL + "/api/version") as res:
        memory = docker("stats", "--no-stream", "--format", "{{.MemUsage}}", container()).strip()
        print(f"        version {json.load(res)['version']}, memory {memory}", flush=True)


def stop():
    """Stops the server while a client holds the mock-call stream open."""
    cookie = "; ".join(f"{c.name}={c.value}" for c in admin.jar)
    req = urllib.request.Request(URL + "/api/mocks/stream", headers={"X-Workspace": made["ws"], "Cookie": cookie})
    try:
        stream = urllib.request.urlopen(req, timeout=60)
        stream.readline()
        threading.Thread(target=drain, args=(stream,), daemon=True).start()
    except OSError as e:
        check(False, "the mock-call stream opens", e)
    cid, began = container(), time.time()
    # Docker kills after 10 seconds by default; 40 here shows how long the server really takes.
    docker("stop", "-t", "40", cid)
    took = time.time() - began
    # The Go server gives open requests 10 seconds, then stops; the rest is Docker on a busy machine.
    check(took < 20, f"it stops by itself with a stream open ({took:.0f} s)")


def drain(stream):
    try:
        stream.read()
    except Exception:  # the connection ends when the server stops
        pass


def sql(query):
    return compose("exec", "-T", "postgres", "psql", "-U", "requara", "-d", "requara", "-v", "ON_ERROR_STOP=1", "-qAtc", query).strip()


# ----- what is compared -----

def database():
    """The schema, the migration tables, and the rows per table that nothing deletes."""
    dump = compose("exec", "-T", "postgres", "pg_dump", "-U", "requara", "-d", "requara", "--schema-only", "--no-owner")
    count = sql("SELECT string_agg(format('SELECT %L, count(*) FROM %I', tablename, tablename), ' UNION ALL ') FROM pg_tables"
                " WHERE schemaname = 'public' AND tablename NOT LIKE 'river%'"
                " AND tablename NOT IN ('auth_states', 'email_logins', 'audit_events', 'sessions', 'desktop_codes')")
    rows = dict(line.split("|") for line in sql(count).splitlines())
    return {
        # pg_dump puts a random key on its \restrict lines.
        "schema": [line for line in dump.splitlines() if not line.startswith(("\\restrict", "\\unrestrict"))],
        "goose version table": sql("SELECT version_id, is_applied FROM goose_db_version ORDER BY id"),
        "River version table": sql("SELECT line, version FROM river_migration ORDER BY 1, 2"),
    }, {k: int(v) for k, v in rows.items()}


def compare_database(before, after):
    for what, want in before[0].items():
        check(after[0][what] == want, f"the {what} did not change", first_difference(want, after[0][what]))
    lost = {t: (n, after[1].get(t, 0)) for t, n in before[1].items() if after[1].get(t, 0) < n}
    check(not lost, f"no table lost rows ({sum(after[1].values())} rows in {len(after[1])} tables)", lost)


# These change with every call.
VOLATILE = {"lastSeenAt", "lastUsedAt"}


def stable(v):
    if isinstance(v, dict):
        return {k: stable(x) for k, x in v.items() if k not in VOLATILE}
    return [stable(x) for x in v] if isinstance(v, list) else v


CLAIMED = {(r["method"], r["path"]) for r in json.loads((PARITY / "claims.json").read_text())}
ROUTES = [(r["method"], r["path"], re.compile("/".join(".*" if s == "*" else "[^/]+" if s.startswith("{") else re.escape(s) for s in r["path"].split("/"))))
          for r in json.loads((PARITY / "routes.json").read_text())]


def ported(method, path):
    """Whether the Rust server answers the route (claims.json of this checkout)."""
    path = path.split("?")[0].split(" ")[0]
    # A fixed segment ranks before a {parameter}, as in the router.
    hits = sorted((p for m, p, rx in ROUTES if m == method and rx.fullmatch(path)), key=lambda p: p.count("{"))
    return bool(hits) and (method, hits[0]) in CLAIMED


def read_all():
    """Every answer a client can read of the data, by path."""
    out = {}
    for path in PATHS:
        status, body = api("GET", path)
        out[path] = [status, stable(body)]
    for path in ("/api/me", "/api/environments"):
        status, body = Browser().api("GET", path, headers={"Authorization": f"Bearer {made['key']}", "X-Workspace": made["ws"]})
        out[f"{path} (with an API key)"] = [status, stable(body)]
    return out


def compare(before, after):
    for path, want in before.items():
        check(want[0] == 200 and after[path] == want, f"GET {path} answers the same", first_difference(want, after[path]))


def first_difference(a, b, at=""):
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if a.get(k) != b.get(k):
                return first_difference(a.get(k), b.get(k), f"{at}.{k}")
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                return first_difference(x, y, f"{at}[{i}]")
    return f"at {at or 'the top'}: {str(a)[:200]!r} became {str(b)[:200]!r}"


# ----- what runs without a request -----

def leave_old_rows():
    """Expired rows for the next start to delete (REQUARA_AUDIT_RETENTION_DAYS is 30)."""
    sql("INSERT INTO auth_states (id, state, expires_at) VALUES ('switch-old', '{}', now() - interval '1 hour')")
    sql("INSERT INTO audit_events (at, actor_kind, action) VALUES (now() - interval '90 days', 'system', 'switch.old')")


def check_prune():
    old = "SELECT (SELECT count(*) FROM auth_states WHERE id = 'switch-old') + (SELECT count(*) FROM audit_events WHERE action = 'switch.old')"
    check(wait_for(lambda: sql(old) == "0", 20), "the prune at start deletes expired sign-in state and old audit events")
    sql("DELETE FROM auth_states WHERE id = 'switch-old'")
    sql("DELETE FROM audit_events WHERE action = 'switch.old'")


def wait_for(test, seconds):
    end = time.time() + seconds
    while not test():
        if time.time() > end:
            return False
        time.sleep(1)
    return True


def check_background(rust):
    res, _ = email_signin(Browser(), f"visitor-{secrets.token_hex(3)}@example.com")
    check(res is not None and res[0][0] in (302, 303), "a sign-in link is mailed and works", "no mail arrived within 10 seconds" if res is None else res[0])

    if rust and not ported("POST", f"/api/monitors/{made['monitor']}/run"):
        missing.add("monitors on their schedule")
    else:
        runs = f"SELECT count(*) FROM monitor_runs WHERE monitor_id = '{made['monitor']}'"
        had = sql(runs)
        sql(f"UPDATE monitors SET enabled = true, next_run_at = now() - interval '1 minute' WHERE id = '{made['monitor']}'")
        check(wait_for(lambda: sql(runs) != had, 90), "a monitor that is due runs")
        sql(f"UPDATE monitors SET enabled = false WHERE id = '{made['monitor']}'")

    marker = f"/api/{secrets.token_hex(8)}"
    Browser().raw("GET", URL + marker)
    check(wait_for(lambda: marker in logs(), 5), "a request is in the server's log")
    check("\x1b[" not in logs(), "the log has no colour codes")


# ----- the data -----

ADMIN = "switch-admin@example.com"
SPEC = (REPO / "server/api/rust/fixtures/seed/shipments.yaml").read_bytes()
made, PATHS = {}, []
admin = Browser()


def api(method, path, body=None, expect=None):
    return admin.api(method, path, body, headers={"X-Workspace": made["ws"]} if "ws" in made else None, expect=expect)


def check_secret(value, what):
    """Sends a request whose script compares the decrypted secret: answers only ever show it masked."""
    script = f'pm.test("secret", () => pm.expect(pm.variables.get("token")).to.equal("{value}"));'
    _, sent = api("POST", f"/api/requests/{made['request']}/send", {"draft": {**made["doc"], "postScript": script}, "environmentId": made["env"]}, expect=200)
    tests = sent["result"].get("tests") or []
    check(sent["result"]["status"] == 200 and len(tests) == 1 and tests[0]["pass"], what, sent["result"])


def mock_answers():
    st, _, out = Browser().raw("GET", URL + made["mock"])
    check(st == 200, "the mock server answers", (st, out[:200]))


def fill():
    res, _ = email_signin(admin, ADMIN, must=True)
    check(res[0][0] in (302, 303), f"signed in as {ADMIN}", res[0])
    _, ws = api("POST", "/api/workspaces", {"name": "Switch rehearsal"}, expect=201)
    made["ws"] = ws["id"]
    st, out = api("PATCH", "/api/me/preferences", {"theme": "light", "codeFontSize": 13})
    check(st < 300, "a preference is saved", (st, out))
    st, out = api("POST", "/api/members/invite", {"email": "invited@example.com", "role": "editor"})
    check(st < 300, "someone is invited", (st, out))

    boundary = "switch" + secrets.token_hex(8)
    form = f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="shipments.yaml"\r\n\r\n'.encode() + SPEC + f"\r\n--{boundary}--\r\n".encode()
    st, _, out = admin.raw("POST", URL + "/api/apis/import", form, {
        "Content-Type": f"multipart/form-data; boundary={boundary}", "X-Requested-With": "requara", "X-Workspace": made["ws"]})
    if st != 201:
        sys.exit(f"import: {st} {out[:400]!r}")
    api_id = json.loads(out)["id"]
    st, out = api("POST", f"/api/apis/{api_id}/publish", {"version": "", "notify": False})
    check(st < 300, "an API is imported and published", (st, out))
    _, mock = api("POST", "/api/mocks", {"apiId": api_id, "name": "Switch mock"}, expect=201)
    made["mock"] = mock["url"].removeprefix(URL) + "/v2/shipments"
    mock_answers()

    _, col = api("POST", "/api/collections", {"name": "Orders"}, expect=201)
    # base is the server's own mock, as seen from inside its container.
    api("PUT", f"/api/collections/{col['id']}/settings", {
        "name": "Orders", "description": "Für die Überprüfung ✓", "preScript": 'pm.variables.set("seen", "1");',
        "variables": [{"key": "base", "value": "http://localhost:8080", "enabled": True}],
        "auth": {"type": "basic", "username": "ada", "password": "pw"}}, expect=200)
    made["doc"] = {"name": "List", "method": "GET", "url": "{{base}}" + made["mock"], "collectionId": col["id"], "folder": "Reads",
                   "headers": [{"key": "X-Token", "value": "{{token}}", "enabled": True}]}
    _, listing = api("POST", "/api/requests", made["doc"], expect=201)
    made["request"] = listing["id"]
    _, create = api("POST", "/api/requests", {
        "name": "Create", "method": "POST", "url": "{{base}}/nothing", "collectionId": col["id"], "folder": "Writes", "bodyMode": "json",
        "body": '{"weight": 1.50, "note": "<ü> & ✓"}', "params": [{"key": "dry", "value": "true", "enabled": False}]}, expect=201)
    api("POST", f"/api/requests/{create['id']}/examples", {"name": "Created", "status": 201, "headers": [], "body": '{"ok":true}'}, expect=201)
    _, env = api("POST", "/api/environments", {"name": "Staging"}, expect=201)
    made["env"] = env["id"]
    api("PUT", f"/api/environments/{env['id']}/variables", [
        {"key": "region", "value": "eu", "kind": "plain", "enabled": True},
        {"key": "token", "value": "go-secret", "kind": "secret", "enabled": True}], expect=200)
    check_secret("go-secret", "a request uses the environment's secret")
    _, mon = api("POST", "/api/monitors", {"name": "Orders health", "target": col["id"], "environmentId": env["id"], "intervalMin": 60, "enabled": False}, expect=201)
    made["monitor"] = mon["id"]
    api("POST", f"/api/monitors/{mon['id']}/run", {}, expect=200)
    _, key = api("POST", "/api/me/keys", {"name": "ci", "scopes": ["full access"], "expiresInDays": 30}, expect=201)
    made["key"] = key["key"]
    entry = sql(f"SELECT id FROM history WHERE workspace_id = '{made['ws']}' ORDER BY created_at LIMIT 1")
    PATHS[:] = [
        "/auth/providers", "/api/me", "/api/me/keys", "/api/me/sessions", "/api/instance", "/api/workspaces", "/api/members", "/api/search?q=ord",
        "/api/apis", *[f"/api/apis/{api_id}{p}" for p in ("", "/operations", "/lint", "/changes", "/docs", "/spec")],
        "/api/collections", f"/api/collections/{col['id']}/settings", f"/api/collections/{col['id']}/export",
        f"/api/requests/{listing['id']}", f"/api/requests/{create['id']}", f"/api/requests/{create['id']}/examples",
        "/api/environments", f"/api/environments/{env['id']}/variables", "/api/history", f"/api/history/{entry}", "/api/cookies",
        "/api/monitors", f"/api/monitors/{mon['id']}/runs", "/api/mocks", "/api/mocks/calls",
        "/api/admin/users", "/api/admin/invites", "/api/admin/workspaces", "/api/admin/settings", "/api/admin/tokens", "/api/admin/audit",
    ]


def change(method, path, body, what):
    """A change through the Rust server, which Go reads back after the rollback."""
    if not ported(method, path):
        return missing.add(f"{method} {path}")
    st, out = api(method, path, body)
    check(st < 300, what, (st, out))


# ----- the run -----

install()

step(f"1. Go ({args.old}): fill a new install")
start(args.old)
fill()
stop()
leave_old_rows()

step("1b. Go, started again: the same checks Rust gets next")
start(args.old)
check_prune()
check_background(rust=False)
answers = read_all()
stop()
tables = database()
leave_old_rows()

step(f"2. Rust ({args.new}), on the data Go wrote")
start(args.new)
check_prune()
now = read_all()
missing.update(f"GET {p}" for p in answers if not ported("GET", p))
compare({p: a for p, a in answers.items() if ported("GET", p)}, now)
mock_answers()
if ported("POST", f"/api/requests/{made['request']}/send"):
    check_secret("go-secret", "a request uses the secret Go encrypted")
check_background(rust=True)
change("PUT", f"/api/environments/{made['env']}/variables", [
    {"key": "region", "value": "us", "kind": "plain", "enabled": True},
    {"key": "token", "value": "rust-secret", "kind": "secret", "enabled": True}], "a variable and a secret are saved")
change("PATCH", "/api/me/preferences", {"codeFontSize": 15}, "a preference is saved")
change("PATCH", f"/api/monitors/{made['monitor']}", {"name": "Orders health (Rust)"}, "a monitor is renamed")
change("POST", "/api/collections", {"name": "Made on Rust"}, "a collection is created")
answers = {p: a for p, a in read_all().items() if ported("GET", p)}
stop()
compare_database(tables, database())
leave_old_rows()

step(f"3. Rollback to Go ({args.old}), on the data Rust wrote")
start(args.old)
check_prune()
compare(answers, read_all())
mock_answers()
check_secret("rust-secret", "a request uses the secret Rust encrypted")
check_background(rust=False)
stop()
compare_database(tables, database())

if missing:
    print(f"\nnot ported to Rust yet ({len(missing)}):" + "".join(f"\n  {m}" for m in sorted(missing)))
    if not args.allow_missing:
        failures.append(f"{len(missing)} routes or jobs are not ported")
print(f"\n{len(failures)} failed" + "".join(f"\n  {f}" for f in failures))
sys.exit(1 if failures else 0)
