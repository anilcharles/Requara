package api

import (
	"crypto/sha256"
	"encoding/base64"
	"net/http"
	"net/url"
	"strings"
	"testing"
)

const (
	fromApp = "X-Requested-With: requara"
	asForm  = "Content-Type: application/x-www-form-urlencoded"
)

// emailFlow starts an email sign-in and returns its flow id. query is added
// to the login link ("" = a browser sign-in).
func (e *testEnv) emailFlow(query string) string {
	e.t.Helper()
	flow := redirect(e.t, e.call("", "GET", "/auth/login?provider=email"+query, nil)).Query().Get("flow")
	if flow == "" {
		e.t.Fatal("the email sign-in started without a flow id")
	}
	return flow
}

// emailLink stands in for the mail: it stores a sign-in link for that
// address and returns the link's token. (Sending the mail needs the job
// queue, which the test server doesn't have.)
func (e *testEnv) emailLink(flow, email string) string {
	e.t.Helper()
	token := "link-" + flow
	e.exec(`INSERT INTO email_logins (token_hash, email, flow_id, expires_at) VALUES ($1, $2, $3, now() + interval '15 minutes')`,
		hashToken(token), email, flow)
	return token
}

func (e *testEnv) invite(ws, email, role string) {
	e.t.Helper()
	e.exec(`INSERT INTO invites (workspace_id, email, role) VALUES ($1, $2, $3)`, ws, email, role)
}

func TestEmailSignIn(t *testing.T) {
	e, ws, _ := oneWorkspace(t)
	e.invite(ws, "ivy@example.test", "viewer")
	flow := e.emailFlow("&redirect=/collections")

	// The email page asks whether its flow is still good.
	var page struct {
		Desktop bool
		Org     string
		Email   string
	}
	decode(t, e.call("", "GET", "/auth/email?flow="+flow, nil), http.StatusOK, &page)
	if page.Desktop || page.Org != testOrg {
		t.Errorf("the flow: %+v", page)
	}
	want(t, e.call("", "GET", "/auth/email?flow=made-up", nil), http.StatusGone)

	// The page the link opens asks whose link it is, which doesn't use it up.
	token := e.emailLink(flow, "ivy@example.test")
	decode(t, e.call("", "GET", "/auth/email?token="+token, nil), http.StatusOK, &page)
	if page.Email != "ivy@example.test" {
		t.Errorf("the link is for %q", page.Email)
	}
	want(t, e.call("", "GET", "/auth/email?token=made-up", nil), http.StatusGone)

	// "Continue" is only accepted from our own pages.
	form := "token=" + token
	want(t, e.call("", "POST", "/auth/email/verify", form, asForm, "Origin: https://evil.example"), http.StatusForbidden)
	if n := e.count(`SELECT count(*) FROM email_logins`); n != 1 {
		t.Fatalf("a refused confirmation used the link up (%d left)", n)
	}

	rec := e.call("", "POST", "/auth/email/verify", form, asForm, "Origin: "+testFrontend)
	if to := redirect(t, rec).String(); to != testFrontend+"/collections" {
		t.Errorf("sent to %s after signing in, want the page the sign-in started from", to)
	}
	c := cookieNamed(rec, sessionCookie)
	if c == nil || !c.HttpOnly || c.Value == "" {
		t.Fatalf("no session cookie: %+v", c)
	}
	cookie := "Cookie: " + sessionCookie + "=" + c.Value

	// Ivy now has an account from the email provider, in the workspace she
	// was invited to, and the invite is used up.
	var me meOut
	decode(t, e.call("", "GET", "/api/me", nil, cookie), http.StatusOK, &me)
	same(t, "ivy", me, meOut{
		ID: "email:ivy@example.test", Email: "ivy@example.test", Name: "ivy", Username: "ivy@example.test",
		WorkspaceID: ws, MemberRole: "viewer", IdentityProvider: "Email",
	})
	if n := e.count(`SELECT count(*) FROM invites`); n != 0 {
		t.Errorf("%d invites left, want 0", n)
	}
	if n := e.count(`SELECT count(*) FROM users WHERE id = 'email:ivy@example.test' AND provider = 'email' AND email_verified AND NOT is_admin`); n != 1 {
		t.Error("ivy's account isn't a verified, non-admin email account")
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'success'
		AND actor_id = 'email:ivy@example.test' AND details->>'provider' = 'email' AND details->>'client' = 'web'`); n != 1 {
		t.Errorf("%d sign-ins in the audit log, want 1", n)
	}

	// The link and the flow work once.
	if msg := signInError(t, e.call("", "POST", "/auth/email/verify", form, asForm)); !strings.Contains(msg, "expired or was already used") {
		t.Errorf("the link a second time: %q", msg)
	}
	want(t, e.call("", "GET", "/auth/email?flow="+flow, nil), http.StatusGone)
	again := e.emailLink(flow, "ivy@example.test") + "-again"
	e.exec(`UPDATE email_logins SET token_hash = $1`, hashToken(again))
	if msg := signInError(t, e.call("", "POST", "/auth/email/verify", "token="+again, asForm)); msg != "sign-in expired, please try again" {
		t.Errorf("a second link on a used flow: %q", msg)
	}
	if n := e.count(`SELECT count(*) FROM sessions WHERE user_id = 'email:ivy@example.test'`); n != 1 {
		t.Errorf("%d sessions for ivy, want 1", n)
	}
}

func TestEmailSignInKeepsStrangersOut(t *testing.T) {
	e, _, _ := oneWorkspace(t)

	// Someone with a link but no invite, account or allowed domain.
	token := e.emailLink(e.emailFlow(""), "mallory@elsewhere.test")
	msg := signInError(t, e.call("", "POST", "/auth/email/verify", "token="+token, asForm))
	if msg != "mallory@elsewhere.test isn't part of "+testOrg+" on Requara. Ask an admin to invite you." {
		t.Errorf("reason: %q", msg)
	}
	if n := e.count(`SELECT count(*) FROM users WHERE email = 'mallory@elsewhere.test'`) + e.count(`SELECT count(*) FROM sessions WHERE user_id LIKE 'email:%'`); n != 0 {
		t.Error("a stranger got an account or a session")
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'failure'
		AND actor_id = 'email:mallory@elsewhere.test' AND details->>'provider' = 'email'`); n != 1 {
		t.Errorf("%d refused sign-ins in the audit log, want 1", n)
	}

	// A deactivated account stays out, invite or not.
	e.exec(`INSERT INTO users (id, username, email, name, disabled_at) VALUES ('email:dan@example.test', 'dan', 'dan@example.test', 'dan', now())`)
	token = e.emailLink(e.emailFlow(""), "dan@example.test")
	if msg := signInError(t, e.call("", "POST", "/auth/email/verify", "token="+token, asForm)); !strings.Contains(msg, "deactivated") {
		t.Errorf("a deactivated account: %q", msg)
	}
}

func TestEmailStart(t *testing.T) {
	e, _, _ := oneWorkspace(t)
	flow := e.emailFlow("")
	body := func(flow, email string) map[string]string { return map[string]string{"flow": flow, "email": email} }

	want(t, e.call("", "POST", "/auth/email/start", body(flow, "ivy@example.test")), http.StatusForbidden)
	for _, bad := range []string{"", "ivy", "@example.test", "ivy@", "ivy smith@example.test"} {
		if rec := e.call("", "POST", "/auth/email/start", body(flow, bad), fromApp); rec.Code != http.StatusBadRequest {
			t.Errorf("address %q: status %d, want 400", bad, rec.Code)
		}
	}
	want(t, e.call("", "POST", "/auth/email/start", body("made-up", "ivy@example.test"), fromApp), http.StatusGone)

	// Someone who may not join gets the same answer as someone who may, and
	// no link.
	var out struct {
		Sent             bool
		ExpiresInMinutes int
	}
	decode(t, e.call("", "POST", "/auth/email/start", body(flow, " Mallory@Elsewhere.test "), fromApp), http.StatusOK, &out)
	if !out.Sent || out.ExpiresInMinutes != 15 {
		t.Errorf("answer: %+v", out)
	}
	if n := e.count(`SELECT count(*) FROM email_logins`); n != 0 {
		t.Errorf("%d links made for someone who may not join, want 0", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'auth.email_link' AND outcome = 'failure' AND actor_label = 'mallory@elsewhere.test'`); n != 1 {
		t.Errorf("%d refused link requests in the audit log, want 1", n)
	}

	// Five links in ten minutes is the limit for one address.
	for i := range 5 {
		e.exec(`INSERT INTO email_logins (token_hash, email, flow_id, expires_at) VALUES ($1, 'olivia@example.test', $2, now() + interval '15 minutes')`,
			hashToken("t"+string(rune('0'+i))), flow)
	}
	want(t, e.call("", "POST", "/auth/email/start", body(flow, "olivia@example.test"), fromApp), http.StatusTooManyRequests)
}

func TestDesktopEmailSignIn(t *testing.T) {
	e, ws, _ := oneWorkspace(t)
	e.invite(ws, "dana@example.test", "editor")
	verifier := strings.Repeat("v", 43)
	sum := sha256.Sum256([]byte(verifier))
	challenge := base64.RawURLEncoding.EncodeToString(sum[:])
	flow := e.emailFlow("&desktop_port=51234&desktop_challenge=" + challenge)

	var page struct{ Desktop bool }
	decode(t, e.call("", "GET", "/auth/email?flow="+flow, nil), http.StatusOK, &page)
	if !page.Desktop {
		t.Error("the email page isn't told the desktop app started this sign-in")
	}

	// The browser is sent to the app's loopback address with a one-time
	// code, and gets no session of its own.
	rec := e.call("", "POST", "/auth/email/verify", "token="+e.emailLink(flow, "dana@example.test"), asForm)
	to := redirect(t, rec)
	if to.Host != "127.0.0.1:51234" || to.Path != "/callback" {
		t.Fatalf("sent to %s, want the desktop app's callback", to)
	}
	code := to.Query().Get("code")
	if code == "" || cookieNamed(rec, sessionCookie) != nil || e.count(`SELECT count(*) FROM sessions WHERE user_id = 'email:dana@example.test'`) != 0 {
		t.Fatal("a desktop sign-in should hand over a code and make no session yet")
	}

	// The app trades the code for a token by proving it started the sign-in.
	trade := func(code, verifier string) map[string]string {
		return map[string]string{"code": code, "verifier": verifier}
	}
	want(t, e.call("", "POST", "/auth/desktop/token", trade(code, "short")), http.StatusBadRequest)
	want(t, e.call("", "POST", "/auth/desktop/token", trade("made-up", verifier)), http.StatusUnauthorized)
	var out struct{ Token string }
	decode(t, e.call("", "POST", "/auth/desktop/token", trade(code, verifier)), http.StatusOK, &out)
	if !strings.HasPrefix(out.Token, desktopTokenPrefix) {
		t.Fatalf("token %q", out.Token)
	}
	var me meOut
	decode(t, e.call(out.Token, "GET", "/api/me", nil), http.StatusOK, &me)
	if me.ID != "email:dana@example.test" || me.MemberRole != "editor" || me.IdentityProvider != "Email" {
		t.Errorf("signed in as %+v", me)
	}
	// The code works once.
	want(t, e.call("", "POST", "/auth/desktop/token", trade(code, verifier)), http.StatusUnauthorized)

	// A wrong verifier gets nothing, and uses the code up.
	e.invite(ws, "erin@example.test", "editor")
	flow = e.emailFlow("&desktop_port=51234&desktop_challenge=" + challenge)
	code = redirect(t, e.call("", "POST", "/auth/email/verify", "token="+e.emailLink(flow, "erin@example.test"), asForm)).Query().Get("code")
	want(t, e.call("", "POST", "/auth/desktop/token", trade(code, strings.Repeat("x", 43))), http.StatusUnauthorized)
	want(t, e.call("", "POST", "/auth/desktop/token", trade(code, verifier)), http.StatusUnauthorized)

	// Someone who may not join: the app is told why, on its own address.
	flow = e.emailFlow("&desktop_port=51234&desktop_challenge=" + challenge)
	to = redirect(t, e.call("", "POST", "/auth/email/verify", "token="+e.emailLink(flow, "mallory@elsewhere.test"), asForm))
	if to.Host != "127.0.0.1:51234" || !strings.Contains(to.Query().Get("error"), "isn't part of") {
		t.Errorf("a refused desktop sign-in was sent to %s", to)
	}
}

// The provider's answer comes back to /auth/callback. Trading the code needs
// the provider, so only the ways it is refused before that are covered here.
func TestCallbackRefusals(t *testing.T) {
	e := newEnv(t)

	// No sign-in was started in this browser.
	if msg := signInError(t, e.call("", "GET", "/auth/callback?code=c&state=s", nil)); msg != "sign-in expired, please try again" {
		t.Errorf("no login-state cookie: %q", msg)
	}
	if msg := signInError(t, e.call("", "GET", "/auth/callback?code=c&state=s", nil, "Cookie: requara_login=Zm9yZ2Vk.Zm9yZ2Vk")); msg != "bad state signature" {
		t.Errorf("a forged login-state cookie: %q", msg)
	}

	begin := func() (cookie, state string) {
		rec := e.call("", "GET", "/auth/login?provider=github", nil)
		return "Cookie: requara_login=" + cookieNamed(rec, "requara_login").Value, redirect(t, rec).Query().Get("state")
	}
	cookie, state := begin()
	if msg := signInError(t, e.call("", "GET", "/auth/callback?code=c&state=not-"+state, nil, cookie)); msg != "state mismatch" {
		t.Errorf("another sign-in's state: %q", msg)
	}
	// The person said no at the provider.
	q := url.Values{"state": {state}, "error": {"access_denied"}, "error_description": {"The user denied access"}}
	rec := e.call("", "GET", "/auth/callback?"+q.Encode(), nil, cookie)
	if msg := signInError(t, rec); msg != "GitHub: access_denied The user denied access" {
		t.Errorf("refused at the provider: %q", msg)
	}
	if c := cookieNamed(rec, "requara_login"); c == nil || c.MaxAge >= 0 {
		t.Errorf("the login-state cookie isn't cleared: %+v", c)
	}

	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'auth.signin' AND outcome = 'failure' AND actor_kind = 'anonymous'`); n != 4 {
		t.Errorf("%d failed sign-ins in the audit log, want 4", n)
	}
	if n := e.count(`SELECT count(*) FROM users`) + e.count(`SELECT count(*) FROM sessions`); n != 0 {
		t.Error("a refused callback made an account or a session")
	}
}

func TestSAMLWithoutSuchAProvider(t *testing.T) {
	e := newEnv(t)
	want(t, e.call("", "GET", "/auth/saml/okta/metadata", nil), http.StatusNotFound)
	// GitHub is configured, but it isn't SAML.
	want(t, e.call("", "GET", "/auth/saml/github/metadata", nil), http.StatusNotFound)
	msg := signInError(t, e.call("", "POST", "/auth/saml/okta/acs", "SAMLResponse=x&RelayState=y", asForm))
	if msg != "that sign-in option is no longer available" {
		t.Errorf("reason: %q", msg)
	}
}

func TestAdminOverviewShowsTheSignInSetup(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	want(t, e.call(owner, "GET", "/api/admin/overview", nil), http.StatusForbidden)

	e.exec(`UPDATE users SET is_admin = true WHERE id = 'olivia'`)
	type counts struct{ Users, Admins, Workspaces int }
	type provider struct {
		ID, Name, Type string
		Public         bool
	}
	var out struct {
		Counts counts
		Server struct {
			Org, URL, OAuthCallback string
			Providers               []provider
			SAML                    []any
		}
	}
	decode(t, e.call(owner, "GET", "/api/admin/overview", nil), http.StatusOK, &out)
	same(t, "counts", out.Counts, counts{Users: 1, Admins: 1, Workspaces: 1})
	if out.Server.Org != testOrg || out.Server.URL != testFrontend || out.Server.OAuthCallback != testFrontend+"/auth/callback" {
		t.Errorf("server: %+v", out.Server)
	}
	same(t, "providers", out.Server.Providers, []provider{
		{ID: "github", Name: "GitHub", Type: "github", Public: true},
		{ID: "email", Name: "Email", Type: "email", Public: true},
	})
	if len(out.Server.SAML) != 0 {
		t.Errorf("SAML providers %v, want none", out.Server.SAML)
	}
}
