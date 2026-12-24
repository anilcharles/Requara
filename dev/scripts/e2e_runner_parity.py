#!/usr/bin/env python3
"""Sends the same requests through the Go and the Rust server and compares them (#668, #1073).

Every case is a saved request, sent once by each server to one local test server that this
script runs. Compared are what the test server received and what each server answered: status,
headers, body, error, the names of the Timeline's phases, cookies, events and test results.

Not compared:
  - the order of the sent headers, and "Accept: */*", which only Rust sends when a request has
    no Accept (#1055);
  - the User-Agent of an OAuth 2.0 token request: Go's default there, Requara/1.0 on Rust;
  - what is random or measured: times, the multipart boundary, a digest's cnonce and response,
    an AWS signature and its date;
  - KNOWN below: each has its reason, and is printed as "known". One that no longer differs
    fails the run, so the list can't go stale.

    REQUARA_E2E_RUST=both ./dev/scripts/e2e-server.sh
    python3 dev/scripts/e2e_runner_parity.py http://localhost:18080 http://127.0.0.1:18090 [case ...]

With case names only those run. It signs in with an email link of its own and removes its two
workspaces and its user at the end. The servers need REQUARA_ALLOW_PRIVATE_NETWORK=true (as
e2e-server.sh sets it), and `go` must be installed for the HTTPS test servers. Exit 1 when a
case differs."""
import atexit, base64, gzip, json, os, re, secrets, socket, socketserver, subprocess, sys, tempfile, threading

if len(sys.argv) < 3:
    sys.exit(__doc__)
GO, RUST, ONLY = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3:]
HERE = os.path.dirname(os.path.abspath(__file__))
# The sign-in helpers the end-to-end scripts share. Setup goes through the Go server.
sys.argv = [sys.argv[0], GO]
ns = {"__file__": __file__}
exec(open(os.path.join(HERE, "e2e_admin.py")).read().split("# ---------------------------------------------------------------------------")[0], ns)
Browser, email_signin, fail, tidy_up, user_path = (ns[k] for k in ("Browser", "email_signin", "fail", "tidy_up", "user_path"))

KNOWN = {}  # case: why it may differ

# ----- the test server -----
received = []  # the requests of the send that is running


def answer(status, headers=(), body=b"", length=True):
    head = [f"HTTP/1.1 {status}", *headers]
    if length:
        head.append(f"Content-Length: {len(body)}")
    return "\r\n".join(head).encode() + b"\r\n\r\n" + body


def chunked(status, headers, *chunks, trailer=""):
    body = b"".join(b"%x\r\n%s\r\n" % (len(c), c) for c in chunks)
    return answer(status, [*headers, "Transfer-Encoding: chunked"], body + b"0\r\n" + trailer.encode() + b"\r\n", length=False)


class Target(socketserver.BaseRequestHandler):
    """One request a connection, read and answered byte by byte: no library changes a header."""

    def handle(self):
        self.request.settimeout(10)
        if self.request.recv(1, socket.MSG_PEEK) == b"\x16":  # a TLS client: answer as nginx does
            self.request.recv(65536)
            self.request.sendall(answer("400 Bad Request", ["Connection: close"], b"plain HTTP here"))
            return
        f = self.request.makefile("rb")
        line = f.readline().decode("latin-1").strip()
        if not line:
            return
        headers = []
        while (h := f.readline().decode("latin-1").strip()):
            name, value = h.split(":", 1)
            headers.append((name.lower(), value.strip()))
        got = dict(headers)
        if got.get("transfer-encoding") == "chunked":
            body = b""
            while (n := int(f.readline(), 16)):
                body += f.read(n)
                f.readline()
            f.readline()
        else:
            body = f.read(int(got.get("content-length", 0)))
        ours = {("user-agent", "Go-http-client/1.1"): ("user-agent", "Requara/1.0")}  # the token request
        received.append({"line": line,
                         "headers": sorted(ours.get(h, h) for h in headers if h != ("accept", "*/*")), "body": body.decode("latin-1")})
        reply = self.reply(line.split()[0], line.split()[1], got, body)
        if reply:
            self.request.sendall(reply)

    def reply(self, method, target, got, body):
        path, _, query = target.partition("?")
        if path.startswith("/redirect/"):
            return answer(f"{path.split('/')[2]} Moved", [f"Location: {ns['unquote'](query)}"], b"moved")
        if path.startswith("/loop"):
            return answer("302 Found", [f"Location: {BASE}/loop"])
        if path in RAW:
            return RAW[path]
        if path == "/digest" and "authorization" not in got:
            return answer("401 Unauthorized", ['WWW-Authenticate: Digest realm="r", qop="auth", nonce="n1", algorithm=MD5'])
        if path == "/token":
            return answer("200 OK", ["Content-Type: application/json"], b'{"access_token":"tok-1","token_type":"Bearer"}')
        if path == "/slow":
            threading.Event().wait(1.5)
        return answer("200 OK", ["Content-Type: application/json", "X-Zeta: 1", "X-Alpha: 2"], b"" if method == "HEAD" else b'{"ok":true}')


ns["unquote"] = __import__("urllib.parse", fromlist=["unquote"]).unquote
BIG = b"0123456789abcdef" * 6000  # over 64 KB
RAW = {
    "/chunked": chunked("200 OK", ["Content-Type: text/plain"], b"one ", b"two"),
    "/chunked-close": chunked("200 OK", ["Content-Type: text/plain", "Connection: close"], b"one ", b"two"),
    "/trailer": chunked("200 OK", ["Trailer: X-Sum"], b"one", trailer="X-Sum: 1\r\n"),
    "/close": answer("200 OK", ["Connection: close"], b"bye"),
    "/close-list": answer("200 OK", ["Connection: X-Hop, Close", "X-Hop: 1"], b"bye"),
    "/keep-alive": answer("200 OK", ["Connection: keep-alive", "Keep-Alive: timeout=5"], b"hi"),
    "/no-length": answer("200 OK", ["Content-Type: text/plain"], b"until the end", length=False),
    "/http10": answer("200 OK", ["Connection: close"], b"old").replace(b"HTTP/1.1", b"HTTP/1.0"),
    "/pragma": answer("200 OK", ["Pragma: no-cache"], b"x"),
    "/trailer-no-chunks": answer("200 OK", ["Trailer: X-Sum"], b"x"),
    "/repeated": answer("200 OK", ["X-Many: b", "X-Many: a", "Set-Cookie: a=1; Path=/", "Set-Cookie: b=2; Path=/"], b"x"),
    "/gzip": answer("200 OK", ["Content-Type: text/plain", "Content-Encoding: gzip"], gzip.compress(b"unpacked", mtime=0)),
    "/gzip-chunked": chunked("200 OK", ["Content-Encoding: gzip"], gzip.compress(b"unpacked", mtime=0)),
    "/not-utf8": answer("200 OK", ["X-Latin: caf?"], b"\x1f\x8b\xe2\x82 end").replace(b"?", b"\xe9"),
    "/nul": answer("200 OK", ["Content-Type: application/octet-stream"], b"a\x00b"),
    "/big": answer("200 OK", ["Content-Type: text/plain"], BIG),
    "/204": answer("204 No Content", length=False),
    "/304": answer("304 Not Modified", ['ETag: "x"'], length=False),
    "/404": answer("404 Not Found", ["Content-Type: application/json"], b'{"error":"no"}'),
    "/reason": answer("299 Something Else", [], b"x"),
    "/events": chunked("200 OK", ["Content-Type: text/event-stream"], b"event: tick\ndata: 1\nid: 7\n\n", b"data: two\ndata: lines\n\n"),
    "/no-location": answer("302 Found", [], b"nowhere"),
    "/hangup": b"",
    "/cut-body": answer("200 OK", ["Content-Length: 50"], b"short", length=False),
    "/cut-chunk": answer("200 OK", ["Transfer-Encoding: chunked"], b"5\r\nhello\r\n", length=False),
    "/cookies-set": answer("200 OK", ["Set-Cookie: sid=abc; Path=/; HttpOnly"], b"x"),
}


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def handle_error(self, request, client_address):
        pass  # a client that goes away is part of some cases


def listen():
    s = Server(("127.0.0.1", 0), Target)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_address[1]


PORT, PORT2 = listen(), listen()
BASE, OTHER = f"http://127.0.0.1:{PORT}", f"http://127.0.0.1:{PORT2}"
with socket.socket() as s:
    s.bind(("127.0.0.1", 0))
    REFUSED = f"http://127.0.0.1:{s.getsockname()[1]}"

MUTE = socket.create_server(("127.0.0.1", 0))  # connects and says nothing

# ----- the cases -----


def kv(**rows):
    return [{"key": k.replace("_", "-"), "value": v, "enabled": True} for k, v in rows.items()]


FILE = {"name": "f.bin", "contentType": "application/x-thing", "data": base64.b64encode(b"\x00\x01file").decode()}
BODIES = {
    "none": {"bodyMode": "none"},
    "json": {"bodyMode": "json", "body": '{"a": 1}'},
    "json empty": {"bodyMode": "json", "body": ""},
    "raw": {"bodyMode": "raw", "body": "text é", "headers": kv(Content_Type="text/plain")},
    "raw empty": {"bodyMode": "raw", "body": ""},
    "urlencoded": {"bodyMode": "form-urlencoded", "body": "a=1&b=two+words"},
    "urlencoded empty": {"bodyMode": "form-urlencoded", "body": ""},
    "graphql": {"bodyMode": "graphql", "body": '{"query":"{ me }"}'},
    "graphql empty": {"bodyMode": "graphql", "body": ""},
    "form-data": {"bodyMode": "form-data", "formData": [
        {"key": "t", "value": "x", "type": "text", "enabled": True},
        {"key": "f", "value": FILE["data"], "type": "file", "fileName": "a b.txt", "contentType": "text/plain", "enabled": True}]},
    "form-data empty": {"bodyMode": "form-data", "formData": []},
    "binary": {"bodyMode": "binary", "bodyFile": FILE},
    "binary empty": {"bodyMode": "binary"},
}
AUTHS = {
    "bearer": {"type": "bearer", "token": "abc"},
    "bearer empty": {"type": "bearer", "token": ""},
    "basic": {"type": "basic", "username": "ann", "password": "pw"},
    "apikey header": {"type": "apikey", "key": "X-Key", "value": "k", "in": "header"},
    "apikey query": {"type": "apikey", "key": "key", "value": "k v", "in": "query"},
    "jwt": {"type": "jwt", "algorithm": "HS256", "secret": "s", "payload": '{"sub":"1"}'},
    "awsv4": {"type": "awsv4", "accessKey": "AK", "secretKey": "SK", "region": "eu-west-1", "service": "s3"},
}


def cases(tls):
    """[(name, request)]: the fields of a saved request."""
    out = []

    def add(name, url, method="GET", **more):
        out.append((name, {"method": method, "url": BASE + url if url.startswith("/") else url, **more}))

    for method in ("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"):
        for name, body in BODIES.items():
            add(f"{method} {name}", "/echo", method, **body)
    for path in RAW:
        if path not in ("/hangup", "/cookies-set", "/no-location"):
            add(f"answer {path[1:]}", path)
    add("answer big, HEAD", "/echo", "HEAD")
    add("own Accept-Encoding", "/echo", headers=kv(Accept_Encoding="gzip, br"))
    add("gzip kept as it came", "/gzip", headers=kv(Accept_Encoding="gzip"))
    add("own headers", "/echo?q=a b&q=2", headers=kv(Accept="application/json", User_Agent="mine", X_Id="1", Connection="keep-alive"), params=kv(p="v w"))
    add("own framing headers", "/echo", "POST", bodyMode="raw", body="x", headers=kv(Content_Length="9", Host="else.test", Transfer_Encoding="chunked"))
    add("big body", "/echo", "POST", bodyMode="raw", body=BIG.decode())

    for code in (301, 302, 303, 307, 308):
        for method in ("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"):
            body = {} if method in ("GET", "HEAD") else BODIES["json"]
            add(f"redirect {code} {method}", f"/redirect/{code}?/echo", method, **body)
        add(f"redirect {code} POST without a body", f"/redirect/{code}?/echo", "POST")
    for name, to in (("port", f"{OTHER}/echo"), ("host", f"http://localhost:{PORT2}/echo")):
        add(f"redirect to another {name}", f"/redirect/302?{to}", auth=AUTHS["bearer"], headers=kv(Cookie="a=1", X_Id="1"))
        add(f"redirect 307 to another {name}", f"/redirect/307?{to}", "POST", auth=AUTHS["basic"], **BODIES["json"])
    add("redirect with a body on GET", "/redirect/302?/echo", **BODIES["json"])
    add("redirect twice", "/redirect/307?/redirect/302?/redirect/307?/echo", "PUT", **BODIES["json"])
    add("redirect with an own Referer", "/redirect/302?/echo", headers=kv(Referer="http://mine.test/"))
    add("redirect with a password in the URL", f"http://ann:pw@127.0.0.1:{PORT}/redirect/302?/echo")
    add("redirect to a password in the URL", f"/redirect/302?http://bob:pw@127.0.0.1:{PORT2}/echo")
    add("redirect without a Location", "/no-location")
    add("redirect to another scheme", "/redirect/302?ftp://127.0.0.1/x")
    add("redirect not followed", "/redirect/302?/echo", settings={"followRedirects": False})
    add("redirect loop", "/loop")
    add("redirect to a refused port", f"/redirect/302?{REFUSED}/x")
    add("redirect to an unknown host", "/redirect/302?http://nope.invalid/x")
    add("redirect to a hang-up", f"/redirect/302?{OTHER}/hangup")
    add("redirect to https", f"/redirect/302?https://localhost:{tls['untrusted']}/x")

    add("cookies: set", "/cookies-set")
    add("cookies: sent", "/echo")
    for name, auth in AUTHS.items():
        add(f"auth {name}", "/echo?a=1", "POST", auth=auth, **BODIES["json"])
    add("auth digest", "/digest", auth={"type": "digest", "username": "ann", "password": "pw"})
    add("auth oauth2", "/echo", auth={"type": "oauth2", "grantType": "client_credentials", "tokenUrl": f"{BASE}/token", "clientId": "c", "clientSecret": "s"})
    for name, url in (("hang-up", f"{BASE}/hangup"), ("refused", REFUSED), ("untrusted", f"https://localhost:{tls['untrusted']}/t")):
        add(f"fails: auth oauth2, token {name}", "/echo", auth={"type": "oauth2", "grantType": "client_credentials", "tokenUrl": url, "clientId": "c", "clientSecret": "s"})

    script = "".join(f"pm.test('{h}', () => pm.expect(pm.response.headers.get('{h}')).to.be.undefined);" for h in ("Connection", "Transfer-Encoding", "Trailer", "Content-Length"))
    for path in ("/chunked-close", "/close", "/keep-alive", "/trailer"):
        add(f"tests see the headers of {path[1:]}", path, postScript=script)
    for path in ("/echo", "/chunked-close", "/hangup"):
        add(f"pm.sendRequest {path[1:]}", "/echo", preScript=f"pm.sendRequest({{url: '{BASE}{path}', method: 'POST'}}, (e, r) => console.log(String(e), r && JSON.stringify(r.headers)));")

    trusted = {"settings": {"caCert": tls["ca"]}}
    for kind in ("h1", "h2"):
        base = f"https://localhost:{tls[kind]}"
        for method in ("GET", "POST", "PUT", "DELETE", "HEAD"):
            for name in ("none", "json"):
                add(f"{kind} {method} {name}", base + "/echo", method, **trusted, **BODIES[name])
        add(f"{kind} trailer", base + "/trailer", **trusted)
        add(f"{kind} 204", base + "/empty", **trusted)
    add("unverified", f"https://127.0.0.1:{tls['untrusted']}/x", settings={"verifySSL": False})
    add("the server's own certificate as the CA", f"https://localhost:{tls['openssl']}/x", settings={"caCert": "{{own}}"})

    add("fails: hang-up", "/hangup")
    add("fails: hang-up, POST", "/hangup", "POST", **BODIES["json"])
    add("fails: refused", REFUSED)
    add("fails: refused https", REFUSED.replace("http:", "https:") + "/x")
    add("fails: unknown host", "http://nope.invalid/x")
    add("fails: https to a plain port", BASE.replace("http:", "https:") + "/v1/users")
    add("fails: https to a plain port, no path", BASE.replace("http:", "https:"))
    add("fails: TLS never answers", f"https://127.0.0.1:{MUTE.getsockname()[1]}/x", settings={"timeoutMs": 400})
    add("fails: timeout", "/slow", settings={"timeoutMs": 400})
    add("fails: a password in the URL", f"http://ann:hunter2@127.0.0.1:{PORT}/hangup?x=1")
    add("fails: unknown scheme", "ftp://127.0.0.1/x")
    add("fails: bad header name", "/echo", headers=[{"key": "a b", "value": "1", "enabled": True}])
    for name in ("untrusted", "openssl"):
        add(f"fails: certificate {name}", f"https://localhost:{tls[name]}/x")
    add("fails: certificate noip, by address", f"https://127.0.0.1:{tls['noip']}/x")
    for name in ("expired", "wronghost"):
        for host in ("localhost", "127.0.0.1"):
            add(f"fails: certificate {name}, {host}", f"https://{host}:{tls[name]}/x", **trusted)
    return out


# ----- comparing -----
RANDOM = [
    (r"[0-9a-f]{60}", "<boundary>"),
    (r'(cnonce|response)="[^"]*"', r'\1="…"'),
    (r"Signature=[0-9a-f]{64}", "Signature=…"),
    (r"\b\d{8}T\d{6}Z", "<time>"), (r"Credential=AK/\d{8}", "Credential=AK/<day>"),
    (r"current time \S+ is", "current time <time> is"),
]


def plain(v):
    text = json.dumps(v, ensure_ascii=False, sort_keys=True)
    for a, b in RANDOM:
        text = re.sub(a.replace('"', r'\\"') if "cnonce" in a else a, b.replace('"', r'\\"') if "cnonce" in a else b, text)
    return json.loads(text)


def view(sent):
    r = dict(sent["result"])
    r["timeline"] = [p["name"] for p in r["timeline"]]
    r.pop("durationMs")
    for e in r.get("events") or []:
        e.pop("atMs", None)
        e.pop("ms", None)
        e.pop("time", None)
    for t in r.get("tests") or []:
        t.pop("ms", None)
    return r


def differences(a, b, path=""):
    if isinstance(a, dict) and isinstance(b, dict):
        return [d for k in sorted({*a, *b}) for d in differences(a.get(k), b.get(k), f"{path}.{k}")]
    if a == b:
        return []
    return [f"{path[1:]}:\n      Go   {json.dumps(a, ensure_ascii=False)[:420]}\n      Rust {json.dumps(b, ensure_ascii=False)[:420]}"]


def main():
    tmp = tempfile.TemporaryDirectory()
    helper = os.path.join(tmp.name, "tls")
    subprocess.run(["go", "build", "-o", helper, os.path.join(HERE, "runner_parity_tls.go")], check=True)
    p = subprocess.Popen([helper], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    atexit.register(p.kill)
    tls = json.loads(p.stdout.readline())

    b = Browser()
    email = f"runner-{secrets.token_hex(3)}@example.com"
    made = [user_path(f"email:{email}")]
    atexit.register(tidy_up, made)
    email_signin(b, email, must=True)
    sides = []
    for name, base in (("Go", GO), ("Rust", RUST)):
        _, ws = b.api("POST", "/api/workspaces", {"name": f"Runner parity {name} {secrets.token_hex(2)}"}, expect=201)
        made.insert(0, f"/api/admin/workspaces/{ws['id']}")
        sides.append((base, {"X-Workspace": ws["id"], "X-Requested-With": "requara", "Content-Type": "application/json"}))
    cookie = "; ".join(f"{c.name}={c.value}" for c in b.jar)

    def send(base, headers, doc):
        received.clear()
        _, made = b.api("POST", "/api/requests", {"name": "Case", **doc}, headers=headers, expect=201)
        st, _, out = b.raw("POST", f"{base}/api/requests/{made['id']}/send", b"{}", {**headers, "Cookie": cookie})
        if st != 200:
            return {"api": [st, out.decode(errors="replace")[:300]]}
        return plain({"received": list(received), **view(json.loads(out))})

    own = __import__("ssl").get_server_certificate(("localhost", tls["openssl"]))
    todo = [c for c in cases(tls) if not ONLY or c[0] in ONLY]
    if ONLY and len(todo) != len(set(ONLY)):
        fail(f"unknown case among {ONLY}")
    differ, known = 0, 0
    for name, doc in todo:
        doc = json.loads(json.dumps({"auth": {"type": "none"}, **doc}).replace("{{own}}", json.dumps(own)[1:-1]))
        go, rust = (send(base, headers, doc) for base, headers in sides)
        if "api" in go or not (name.startswith("fails:") or go.get("received") or go.get("status")):
            fail(f"{name}: nothing was sent, so the case compares nothing: {json.dumps(go)[:300]}")
        d = differences(go, rust)
        if name in KNOWN and d:
            known += 1
            print(f"  known   {name}: {KNOWN[name]}")
        elif name in KNOWN:
            differ += 1
            print(f"  DIFFERS {name}: listed in KNOWN, but it matches now; take it out")
        elif d:
            differ += 1
            print(f"  DIFFERS {name}")
            for line in d:
                print(f"    {line}")
    print(f"{len(todo)} cases: {len(todo) - differ - known} match, {known} known, {differ} differ")
    sys.exit(1 if differ else 0)


main()
