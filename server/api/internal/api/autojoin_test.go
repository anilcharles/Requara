package api

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/auth"
)

// ssoSignIn finishes an SSO sign-in for claims, as the provider callback does.
func (e *testEnv) ssoSignIn(cl *auth.Claims) *httptest.ResponseRecorder {
	e.t.Helper()
	rec := httptest.NewRecorder()
	r := httptest.NewRequest(http.MethodGet, "/auth/callback", nil)
	e.srv.completeSignIn(rec, r, &auth.Result{Provider: "company", Claims: cl, Redirect: "/"})
	return rec
}

func (e *testEnv) roleIn(ws, user string) string {
	e.t.Helper()
	var role string
	if n := e.count(`SELECT count(*) FROM members WHERE workspace_id = $1 AND user_id = $2`, ws, user); n == 0 {
		return ""
	}
	e.scan(&role, `SELECT role FROM members WHERE workspace_id = $1 AND user_id = $2`, ws, user)
	return role
}

// A new SSO user from an allowed domain, with no invite, joins only the
// workspaces an admin marked "everyone joins", as a viewer; a member of
// REQUARA_ADMIN_GROUPS joins as owner; someone who may not sign in joins
// nothing.
func TestSSOSignInAutoJoin(t *testing.T) {
	e := newEnv(t)
	open := e.workspace("Everyone")
	e.exec(`UPDATE workspaces SET auto_join = true WHERE id = $1`, open)
	closed := e.workspace("Closed")
	e.srv.cfg.AllowedDomains = []string{"example.com"}
	e.srv.cfg.AdminGroups = []string{"requara-admins"}

	e.ssoSignIn(&auth.Claims{Subject: "company:dana", Email: "dana@example.com", Name: "Dana", EmailVerified: true})
	if got := e.roleIn(open, "company:dana"); got != "viewer" {
		t.Errorf("new user in the everyone-joins workspace: role %q, want viewer", got)
	}
	if got := e.roleIn(closed, "company:dana"); got != "" {
		t.Errorf("new user in a workspace without auto-join: role %q, want none", got)
	}

	e.ssoSignIn(&auth.Claims{Subject: "company:ops", Email: "ops@example.com", EmailVerified: true, Groups: []string{"requara-admins"}})
	if got := e.roleIn(open, "company:ops"); got != "owner" {
		t.Errorf("admin-group member: role %q, want owner", got)
	}

	e.ssoSignIn(&auth.Claims{Subject: "company:mallory", Email: "mallory@elsewhere.example", EmailVerified: true})
	if n := e.count(`SELECT count(*) FROM members WHERE user_id = 'company:mallory'`) + e.count(`SELECT count(*) FROM users WHERE id = 'company:mallory'`); n != 0 {
		t.Errorf("a user from a domain that isn't allowed got an account or a membership (%d rows)", n)
	}
}
