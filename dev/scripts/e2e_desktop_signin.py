#!/usr/bin/env python3
"""End-to-end test of sign-in from the desktop app: the installed app, a real
server and Keycloak, with this script in the place of the browser.

    REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh   # once: the signed app, with its test hooks
    python3 dev/scripts/e2e_desktop_signin.py [http://localhost:8080]

The server is any running one whose first sign-in option is Keycloak's login
form: the dev server ("Develop" in CONTRIBUTING.md) or the one from
dev/scripts/e2e-server.sh (http://localhost:18080). Keycloak's address comes
from the server's own redirect, so it needs no setting.

    --app PATH         the installed app (default /Applications/Requara.app)
    --user NAME        who signs in (default alex.chen)
    --timeout SECONDS  for each step (default 60)
    --screenshot PATH  also keep a screenshot of the signed-in app: the app takes
                       it itself --timeout seconds after it starts, then quits
    REQUARA_E2E_PASSWORD  that person's password (default: the dev realm's)

What it does:
  1. starts the app with REQUARA_SHOT_SIGNIN=flow:<server>, which checks the
     server and starts sign-in with its first option, and reads the sign-in
     address the app writes to REQUARA_SHOT_BROWSER_FILE instead of opening a
     browser;
  2. sends the app's listener two requests that aren't the callback (a wrong
     path, and a wrong path and method) and expects 404 for both;
  3. signs in at Keycloak and follows the redirects to
     http://127.0.0.1:<port>/callback?code=…, as the browser would;
  4. waits for the app to say it is signed in and as whom
     (REQUARA_SHOT_STATE_FILE), then quits the app.

The app is only ever started from the signed install, in screenshot mode, where
it leaves the keychain and its saved settings alone: no password prompt, and
the next normal start finds everything as it was. The password, the sign-in
code and the session token are never printed. The files the app writes go in a
temporary folder that is removed at the end."""
import argparse, html, http.client, http.cookiejar, os, re, shutil, subprocess, sys, tempfile, time
import urllib.error, urllib.parse, urllib.request

HOOKS = (b"REQUARA_SHOT_BROWSER_FILE", b"REQUARA_SHOT_STATE_FILE")


class Failed(Exception):
    pass


def ok(msg):
    print("  ok  " + msg, flush=True)


def shown(url):
    """An address without its query, so no sign-in code reaches the output."""
    u = urllib.parse.urlsplit(url)
    return f"{u.scheme}://{u.netloc}{u.path}"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


class Browser:
    """A cookie jar and no automatic redirects, like stepping through a browser."""

    def __init__(self):
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar), NoRedirect)

    def raw(self, method, url, data=None, headers=None):
        req = urllib.request.Request(url, data=data, method=method, headers=headers or {})
        try:
            r = self.opener.open(req, timeout=30)
            out = (r.status, r.headers, r.read())
        except urllib.error.HTTPError as e:
            out = (e.code, e.headers, e.read())
        except OSError as e:
            raise Failed(f"{method} {shown(url)}: {e}")
        for c in self.jar:  # browsers treat localhost as secure; Python's jar doesn't
            c.secure = False
        return out


def check_app(app):
    """The binary to start: only a signed install with the test hooks."""
    binary = os.path.join(app, "Contents", "MacOS", "requara")
    if not os.path.isfile(binary):
        raise Failed(f"{app} isn't installed: run REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh")
    sig = subprocess.run(["codesign", "-dvv", app], capture_output=True, text=True)
    if "Authority=Apple Development" not in sig.stdout + sig.stderr:
        raise Failed(
            f"{app} is not signed with the Apple Development identity, so starting it could ask for the "
            "keychain password: run REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh"
        )
    with open(binary, "rb") as f:
        code = f.read()
    missing = [h.decode() for h in HOOKS if h not in code]
    if missing:
        raise Failed(
            f"{app} was built without the test hooks ({', '.join(missing)}): "
            "run REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh"
        )
    return binary


def wait_for(what, read, proc, timeout):
    """Polls `read` until it gives something; fails if the app quits first."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        got = read()
        if got:
            return got
        if proc.poll() is not None:
            raise Failed(f"the app quit (exit {proc.returncode}) while waiting for {what}")
        time.sleep(0.2)
    raise Failed(f"timed out after {timeout}s waiting for {what}")


def read_text(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    except (OSError, UnicodeDecodeError):
        return ""


def listener_status(port, method, target):
    """What the app's sign-in listener answers to one request."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request(method, target)
        return conn.getresponse().status
    except OSError as e:
        raise Failed(f"{method} {target} to the app's listener on port {port}: {e}")
    finally:
        conn.close()


def sign_in_as_the_browser(login_url, callback, user, password):
    """From the app's sign-in address to the callback address the server ends at."""
    b = Browser()
    url, method, data, headers = login_url, "GET", None, {}
    posted = False
    for _ in range(20):
        st, h, page = b.raw(method, url, data, headers)
        method, data, headers = "GET", None, {}
        if st in (301, 302, 303, 307, 308) and h.get("Location"):
            nxt = urllib.parse.urljoin(url, h["Location"])
            if nxt.startswith(callback):
                return nxt
            if nxt.startswith("http://127.0.0.1:") and "/callback" in nxt:
                raise Failed(f"the server sent the browser to {shown(nxt)}, not to the app's {callback}")
            url = nxt
            continue
        if st == 200 and not posted and re.search(rb'name="password"', page):
            action = re.search(rb'<form[^>]*\baction="([^"]+)"', page)
            if not action:
                raise Failed(f"the login form at {shown(url)} has no address to post to")
            url = urllib.parse.urljoin(url, html.unescape(action.group(1).decode()))
            method = "POST"
            data = urllib.parse.urlencode({"username": user, "password": password, "credentialId": ""}).encode()
            headers = {"Content-Type": "application/x-www-form-urlencoded"}
            posted = True
            continue
        if st == 200 and posted:
            raise Failed(f"signing in as {user} didn't go through: {shown(url)} showed a page again (wrong password?)")
        raise Failed(
            f"{shown(url)} answered {st} where a redirect or Keycloak's login form was expected "
            "(is the server's first sign-in option Keycloak?)"
        )
    raise Failed("more than 20 redirects without reaching the app's callback")


def run(args, tmp):
    server = args.server.rstrip("/")
    password = os.environ.get("REQUARA_E2E_PASSWORD", "requara-dev")
    binary = check_app(args.app)

    b = Browser()
    st, _, _ = b.raw("GET", server + "/api/version")
    if st != 200:
        raise Failed(f"{server}/api/version answered {st}: is the server running?")

    browser_file = os.path.join(tmp, "browser-url")
    state_file = os.path.join(tmp, "state")
    shot = os.path.join(tmp, "signed-in.png")
    # The caller's environment without its REQUARA_SHOT_* test hooks: a leftover
    # REQUARA_SHOT_SERVER and _TOKEN would start the app already signed in.
    env = {k: v for k, v in os.environ.items() if not k.startswith("REQUARA_SHOT_")}
    env.update(
        REQUARA_SHOT=shot,
        # The app renders its window to REQUARA_SHOT after this many seconds and
        # quits. Without --screenshot that is longer than every step together,
        # and the app is quit as soon as the check is over.
        REQUARA_SHOT_WAIT=str(args.timeout if args.screenshot else args.timeout * 4 + 30),
        REQUARA_SHOT_SIGNIN="flow:" + server,
        REQUARA_SHOT_BROWSER_FILE=browser_file,
        REQUARA_SHOT_STATE_FILE=state_file,
    )
    log = open(os.path.join(tmp, "app.log"), "wb")
    proc = subprocess.Popen([binary], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    try:
        def state():
            return read_text(state_file)

        def login_address():
            s = state()
            if s.startswith("failed "):
                raise Failed("the app couldn't start sign-in: " + s[len("failed "):])
            url = read_text(browser_file)
            return url if re.search(r"[?&]desktop_challenge=[\w-]{43}$", url) else None

        url = wait_for("the app's sign-in address", login_address, proc, args.timeout)
        q = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
        if not url.startswith(server + "/auth/login?") or not q.get("provider") or not q.get("desktop_port"):
            raise Failed(f"the app's sign-in address is not {server}/auth/login with a provider and a port: {shown(url)}")
        port = int(q["desktop_port"][0])
        ok(f"the app asks the browser for {shown(url)}, provider {q['provider'][0]}, and listens on 127.0.0.1:{port}")

        for method, target in (("GET", "/favicon.ico"), ("POST", "/not-the-callback?code=nope")):
            st = listener_status(port, method, target)
            if st != 404:
                raise Failed(f"{method} {target.split('?')[0]} to the app's listener: want 404, got {st}")
        # The app writes its state every 200 ms, so the file can still say
        # "checking" or "choose" (or what it said before these requests): wait
        # for "waiting", then see that it is still there a few writes later.
        def waiting():
            s = state()
            if s.startswith("failed "):
                raise Failed(
                    "after two requests that aren't the callback the app should still be waiting, "
                    "but sign-in failed: " + s[len("failed "):]
                )
            return s == "waiting"

        try:
            wait_for("the app to wait for the callback", waiting, proc, args.timeout)
        except Failed as e:
            raise Failed(f"{e} (the app's state: {state() or 'none yet'})")
        time.sleep(0.6)
        if proc.poll() is not None:
            raise Failed(f"the app quit (exit {proc.returncode}) after two requests that aren't the callback")
        if not waiting():
            raise Failed(f"after two requests that aren't the callback the app should still be waiting, but says: {state()}")
        ok("requests that aren't the callback (wrong path; wrong path and method) get 404 and the app keeps waiting")

        callback = f"http://127.0.0.1:{port}/callback?"
        final = sign_in_as_the_browser(url, callback, args.user, password)
        if not urllib.parse.parse_qs(urllib.parse.urlsplit(final).query).get("code"):
            raise Failed("the server's redirect to the app's callback carries no sign-in code")
        ok(f"signed in as {args.user} at the provider; the server redirects to {shown(final)} with a code")

        st, _, page = b.raw("GET", final)
        if st != 200 or b"signed in to Requara" not in page:
            raise Failed(f"the app's callback answered {st}, not its \"You're signed in\" page")
        ok("the app's callback answers 200 with its \"You're signed in\" page")

        def signed_in():
            s = state()
            if s.startswith("failed "):
                raise Failed("the app didn't end up signed in: " + s[len("failed "):])
            return s if s.startswith("signed-in ") else None

        s = wait_for("the app to be signed in", signed_in, proc, args.timeout)
        email = s[len("signed-in "):]
        if "@" not in email:
            raise Failed(f"the app is signed in but names no account: {s}")
        ok(f"the app exchanged the code and is signed in as {email}")

        if args.screenshot:
            try:
                proc.wait(timeout=args.timeout + 20)
            except subprocess.TimeoutExpired:
                raise Failed("the app didn't take its screenshot and quit")
            if not os.path.isfile(shot):
                raise Failed("the app quit without writing its screenshot")
            shutil.copyfile(shot, args.screenshot)
            ok(f"screenshot of the signed-in app: {args.screenshot}")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        log.close()


def main():
    p = argparse.ArgumentParser(description="End-to-end test of sign-in from the desktop app.")
    p.add_argument("server", nargs="?", default="http://localhost:8080")
    p.add_argument("--app", default="/Applications/Requara.app")
    p.add_argument("--user", default="alex.chen")
    p.add_argument("--timeout", type=int, default=60)
    p.add_argument("--screenshot")
    args = p.parse_args()

    print(f"desktop sign-in: {args.app} against {args.server}")
    tmp = tempfile.mkdtemp(prefix="requara-desktop-signin-")
    try:
        run(args, tmp)
    except Failed as e:
        sys.exit(f"FAIL {e}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print("PASS desktop sign-in")


if __name__ == "__main__":
    main()
