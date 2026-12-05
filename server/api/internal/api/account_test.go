package api

import (
	"net/http"
	"net/url"
	"testing"
)

// meOut is the part of GET /api/me these tests read.
type meOut struct {
	ID, Email, Name, Username string
	WorkspaceID, MemberRole   string
	CanEdit, IsAdmin          bool
	IdentityProvider          string
	AccountURL                string `json:"accountUrl"`
}

func TestMe(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	e.user("victor")
	e.join(ws, "victor", "viewer")
	victor := e.session("victor")

	want(t, e.call("", "GET", "/api/me", nil), http.StatusUnauthorized)

	// Signed in with a provider this server has: its name and account link.
	e.exec(`UPDATE users SET provider = 'github' WHERE id = 'olivia'`)
	var me meOut
	decode(t, e.call(owner, "GET", "/api/me", nil), http.StatusOK, &me)
	same(t, "the owner", me, meOut{
		ID: "olivia", Email: "olivia@example.test", Name: "olivia", Username: "olivia",
		WorkspaceID: ws, MemberRole: "owner", CanEdit: true,
		IdentityProvider: "GitHub", AccountURL: testGitHub + "/settings/profile",
	})

	// A provider that was removed from the configuration since, and an
	// account that never recorded one.
	e.exec(`UPDATE users SET provider = 'okta' WHERE id = 'olivia'`)
	for token, who := range map[string]meOut{
		owner:  {ID: "olivia", Email: "olivia@example.test", MemberRole: "owner", CanEdit: true},
		victor: {ID: "victor", Email: "victor@example.test", MemberRole: "viewer"},
	} {
		decode(t, e.call(token, "GET", "/api/me", nil), http.StatusOK, &me)
		who.Name, who.Username, who.WorkspaceID = who.ID, who.ID, ws
		who.IdentityProvider = "your identity provider"
		same(t, who.ID, me, who)
	}

	// Someone in no workspace can still ask who they are.
	nobody := e.user("nina")
	decode(t, e.call(nobody, "GET", "/api/me", nil), http.StatusOK, &me)
	if me.ID != "nina" || me.WorkspaceID != "" || me.MemberRole != "" {
		t.Errorf("someone in no workspace: %+v", me)
	}
}

func TestProviders(t *testing.T) {
	e := newEnv(t)
	var out struct {
		Org       string
		Providers []struct{ ID, Name, Type string }
	}
	// The sign-in page asks before anyone is signed in.
	decode(t, e.call("", "GET", "/auth/providers", nil), http.StatusOK, &out)
	if out.Org != testOrg {
		t.Errorf("org %q, want %q", out.Org, testOrg)
	}
	same(t, "providers, in the configured order", out.Providers, []map[string]string{
		{"ID": "github", "Name": "GitHub", "Type": "github"},
		{"ID": "email", "Name": "Email", "Type": "email"},
	})
}

// redirect checks that the response sends the browser somewhere and returns
// where.
func redirect(t *testing.T, rec interface {
	Result() *http.Response
}) *url.URL {
	t.Helper()
	res := rec.Result()
	if res.StatusCode != http.StatusFound {
		t.Fatalf("status %d, want a redirect (302)", res.StatusCode)
	}
	u, err := url.Parse(res.Header.Get("Location"))
	if err != nil {
		t.Fatal(err)
	}
	return u
}

// signInError checks that the browser was sent back to the sign-in page and
// returns the reason it was given.
func signInError(t *testing.T, rec interface {
	Result() *http.Response
}) string {
	t.Helper()
	u := redirect(t, rec)
	if got := u.Scheme + "://" + u.Host + u.Path; got != testFrontend+"/signin" {
		t.Fatalf("sent to %s, want the sign-in page", u)
	}
	return u.Query().Get("error")
}

func cookieNamed(rec interface {
	Result() *http.Response
}, name string) *http.Cookie {
	for _, c := range rec.Result().Cookies() {
		if c.Name == name {
			return c
		}
	}
	return nil
}

func TestLoginStartsAtTheChosenProvider(t *testing.T) {
	e := newEnv(t)

	// Two providers: the browser has to say which.
	if msg := signInError(t, e.call("", "GET", "/auth/login", nil)); msg != "choose how to sign in" {
		t.Errorf("no provider chosen: %q", msg)
	}
	if msg := signInError(t, e.call("", "GET", "/auth/login?provider=okta", nil)); msg != "choose how to sign in" {
		t.Errorf("unknown provider: %q", msg)
	}

	// GitHub: off to its authorize page, with the state kept in a cookie.
	rec := e.call("", "GET", "/auth/login?provider=github&redirect=/collections&login_hint=olivia", nil)
	to := redirect(t, rec)
	q := to.Query()
	if got := to.Scheme + "://" + to.Host + to.Path; got != testGitHub+"/login/oauth/authorize" {
		t.Errorf("sent to %s, want GitHub's authorize page", got)
	}
	if q.Get("client_id") != "test-client" || q.Get("redirect_uri") != testFrontend+"/auth/callback" || q.Get("login") != "olivia" {
		t.Errorf("authorize query: %v", q)
	}
	if q.Get("state") == "" || q.Get("code_challenge") == "" || q.Get("code_challenge_method") != "S256" {
		t.Errorf("no state or PKCE challenge in %v", q)
	}
	c := cookieNamed(rec, "requara_login")
	if c == nil || !c.HttpOnly || c.Path != "/auth" || c.Value == "" {
		t.Errorf("login-state cookie: %+v", c)
	}
	if n := e.count(`SELECT count(*) FROM auth_states`); n != 0 {
		t.Errorf("%d stored states after a GitHub start, want 0 (its state is in the cookie)", n)
	}

	// Email: to our own page, with the state stored on the server.
	rec = e.call("", "GET", "/auth/login?provider=email&login_hint=ivy%40example.test", nil)
	to = redirect(t, rec)
	if got := to.Scheme + "://" + to.Host + to.Path; got != testFrontend+"/signin/email" {
		t.Errorf("sent to %s, want the email sign-in page", got)
	}
	if to.Query().Get("email") != "ivy@example.test" {
		t.Errorf("the email page isn't given the address: %s", to)
	}
	flow := to.Query().Get("flow")
	if flow == "" || e.count(`SELECT count(*) FROM auth_states WHERE id = $1 AND expires_at > now()`, flow) != 1 {
		t.Errorf("flow %q isn't stored", flow)
	}
	if cookieNamed(rec, "requara_login") != nil {
		t.Error("an email start set the login-state cookie")
	}
}

func TestLogout(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var out struct{ LogoutURL string }

	// The desktop app, with its token.
	decode(t, e.call(owner, "POST", "/auth/logout", nil), http.StatusOK, &out)
	if out.LogoutURL != testFrontend+"/signin" {
		t.Errorf("logoutUrl %q", out.LogoutURL)
	}
	want(t, e.call(owner, "GET", "/api/me", nil), http.StatusUnauthorized)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'auth.signout' AND actor_id = 'olivia' AND details->>'client' = 'desktop'`); n != 1 {
		t.Errorf("%d desktop sign-outs in the audit log, want 1", n)
	}

	// The browser, with its cookie: only from our own app.
	e.exec(`INSERT INTO sessions (id_hash, user_id, id_token, provider, expires_at) VALUES ($1, 'olivia', '', 'github', now() + interval '1 hour')`,
		hashToken("browser-cookie"))
	const cookie = "Cookie: " + sessionCookie + "=browser-cookie"
	want(t, e.call("", "GET", "/api/me", nil, cookie), http.StatusOK)
	want(t, e.call("", "POST", "/auth/logout", nil, cookie), http.StatusForbidden)
	want(t, e.call("", "GET", "/api/me", nil, cookie), http.StatusOK)

	rec := e.call("", "POST", "/auth/logout", nil, cookie, "X-Requested-With: requara")
	decode(t, rec, http.StatusOK, &out)
	if out.LogoutURL != testFrontend+"/signin" {
		t.Errorf("logoutUrl %q", out.LogoutURL)
	}
	if c := cookieNamed(rec, sessionCookie); c == nil || c.MaxAge >= 0 {
		t.Errorf("the session cookie isn't cleared: %+v", c)
	}
	want(t, e.call("", "GET", "/api/me", nil, cookie), http.StatusUnauthorized)
	if n := e.count(`SELECT count(*) FROM sessions`); n != 0 {
		t.Errorf("%d sessions left, want 0", n)
	}

	// Signing out twice, or without a session, is not an error.
	want(t, e.call("", "POST", "/auth/logout", nil, "X-Requested-With: requara"), http.StatusOK)
}
