package api

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// world is two workspaces that must not see each other: Acme (olivia owns
// it, edith edits, victor views) and Other (mallory owns it). nomad belongs
// to none.
type world struct {
	*testEnv
	acme, other                           string
	olivia, edith, victor, mallory, nomad string
	// things in Acme
	request, collection, environment, example string
}

func newWorld(t *testing.T) *world {
	e := newEnv(t)
	w := &world{testEnv: e}
	w.olivia, w.edith, w.victor, w.mallory, w.nomad = e.user("olivia"), e.user("edith"), e.user("victor"), e.user("mallory"), e.user("nomad")
	w.acme, w.other = e.workspace("Acme"), e.workspace("Other")
	e.join(w.acme, "olivia", "owner")
	e.join(w.acme, "edith", "editor")
	e.join(w.acme, "victor", "viewer")
	e.join(w.other, "mallory", "owner")

	w.collection = newCollection(t, e, w.olivia, "Acme orders")
	var d requestDoc
	decode(t, e.call(w.olivia, "POST", "/api/requests", map[string]any{"name": "Acme request", "url": "https://acme.test", "collectionId": w.collection}), http.StatusCreated, &d)
	w.request = d.ID
	w.environment = newEnvironment(t, e, w.olivia, map[string]any{"name": "Acme staging"})
	want(t, e.call(w.olivia, "PUT", "/api/environments/"+w.environment+"/variables", []map[string]any{{"key": "acme_var", "value": "acme-value", "enabled": true}}), http.StatusOK)
	var ex struct{ ID string }
	decode(t, e.call(w.olivia, "POST", "/api/requests/"+w.request+"/examples", map[string]any{"name": "Acme example"}), http.StatusCreated, &ex)
	w.example = ex.ID
	return w
}

type endpoint struct {
	method, path string
	body         any
	write        bool // needs the editor or owner role
	okStatus     int  // what an editor gets
}

// endpoints are the request, collection and environment calls, aimed at
// Acme's things.
func (w *world) endpoints() []endpoint {
	return []endpoint{
		{"GET", "/api/collections", nil, false, 200},
		{"GET", "/api/requests/" + w.request, nil, false, 200},
		{"GET", "/api/requests/" + w.request + "/examples", nil, false, 200},
		{"GET", "/api/collections/" + w.collection + "/settings", nil, false, 200},
		{"GET", "/api/collections/" + w.collection + "/export", nil, false, 200},
		{"GET", "/api/environments", nil, false, 200},
		{"GET", "/api/environments/" + w.environment + "/variables", nil, false, 200},

		{"POST", "/api/requests", map[string]any{"name": "new"}, true, 201},
		{"PUT", "/api/requests/" + w.request, map[string]any{"name": "Acme request", "method": "GET", "url": "https://acme.test"}, true, 200},
		{"POST", "/api/requests/" + w.request + "/examples", map[string]any{"name": "e"}, true, 201},
		{"POST", "/api/collections", map[string]any{"name": "new"}, true, 201},
		{"POST", "/api/collections/import", map[string]any{"format": "curl", "data": "curl https://x.test"}, true, 201},
		{"PATCH", "/api/collections/" + w.collection, map[string]any{"name": "Acme orders"}, true, 204},
		{"PUT", "/api/collections/" + w.collection + "/settings", map[string]any{"name": "Acme orders"}, true, 200},
		{"POST", "/api/environments", map[string]any{"name": "new"}, true, 201},
		{"PUT", "/api/environments/" + w.environment + "/variables", []map[string]any{{"key": "acme_var", "value": "acme-value", "enabled": true}}, true, 200},
		// Deletes last: they remove what the calls above use.
		{"DELETE", "/api/examples/" + w.example, nil, true, 204},
		{"DELETE", "/api/requests/" + w.request, nil, true, 204},
		{"DELETE", "/api/collections/" + w.collection, nil, true, 204},
	}
}

// snapshot is everything stored for the requests, collections and
// environments of every workspace, to prove a refused call changed nothing.
func (w *world) snapshot() string {
	w.t.Helper()
	var s string
	w.scan(&s, `SELECT concat_ws(' | ',
		(SELECT string_agg(r::text, ',' ORDER BY id) FROM requests r),
		(SELECT string_agg(c::text, ',' ORDER BY id) FROM collections c),
		(SELECT string_agg(x::text, ',' ORDER BY id) FROM request_examples x),
		(SELECT string_agg(n::text, ',' ORDER BY id) FROM environments n),
		(SELECT string_agg(v::text, ',' ORDER BY id) FROM env_vars v))`)
	return s
}

func TestNotSignedIn(t *testing.T) {
	w := newWorld(t)
	before := w.snapshot()
	expired := w.session("olivia")
	w.exec(`UPDATE sessions SET expires_at = now() - interval '1 minute' WHERE id_hash = $1`, hashToken(expired))
	callers := map[string]string{
		"no credentials":        "",
		"a token nobody has":    desktopTokenPrefix + "made-up",
		"an expired session":    expired,
		"an API key nobody has": "rk_made_up",
	}
	for who, token := range callers {
		for _, ep := range w.endpoints() {
			rec := w.call(token, ep.method, ep.path, ep.body)
			if rec.Code != http.StatusUnauthorized {
				t.Errorf("%s: %s %s → %d, want 401; body: %s", who, ep.method, ep.path, rec.Code, rec.Body.String())
			}
			if strings.Contains(rec.Body.String(), "Acme") || strings.Contains(rec.Body.String(), "acme") {
				t.Errorf("%s: %s %s shows Acme's data: %s", who, ep.method, ep.path, rec.Body.String())
			}
		}
	}
	if w.snapshot() != before {
		t.Error("a call without a valid sign-in changed stored data")
	}
}

func TestDisabledAccountIsSignedOut(t *testing.T) {
	w := newWorld(t)
	want(t, w.call(w.olivia, "GET", "/api/collections", nil), http.StatusOK)
	w.exec(`UPDATE users SET disabled_at = now() WHERE id = 'olivia'`)
	want(t, w.call(w.olivia, "GET", "/api/collections", nil), http.StatusUnauthorized)
	want(t, w.call(w.olivia, "DELETE", "/api/requests/"+w.request, nil), http.StatusUnauthorized)
}

func TestCookieSessionNeedsTheAppHeaderForWrites(t *testing.T) {
	w := newWorld(t)
	w.exec(`INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, 'olivia', '', now() + interval '1 hour')`, hashToken("browser-cookie"))
	const cookie = "Cookie: " + sessionCookie + "=browser-cookie"
	before := w.snapshot()

	want(t, w.call("", "GET", "/api/requests/"+w.request, nil, cookie), http.StatusOK)
	// A write from another site's page carries the cookie but not our header.
	for _, ep := range w.endpoints() {
		if !ep.write {
			continue
		}
		if rec := w.call("", ep.method, ep.path, ep.body, cookie); rec.Code != http.StatusForbidden {
			t.Errorf("%s %s without X-Requested-With → %d, want 403", ep.method, ep.path, rec.Code)
		}
	}
	if w.snapshot() != before {
		t.Error("a write without the X-Requested-With header changed stored data")
	}
	want(t, w.call("", "PATCH", "/api/collections/"+w.collection, map[string]any{"name": "Renamed"}, cookie, "X-Requested-With: requara"), http.StatusNoContent)
	want(t, w.call("", "GET", "/api/collections", nil, "Cookie: "+sessionCookie+"=someone-elses-guess"), http.StatusUnauthorized)
}

func TestEditorAndOwnerMayWrite(t *testing.T) {
	for _, who := range []string{"owner", "editor"} {
		t.Run(who, func(t *testing.T) {
			w := newWorld(t)
			token := map[string]string{"owner": w.olivia, "editor": w.edith}[who]
			for _, ep := range w.endpoints() {
				if rec := w.call(token, ep.method, ep.path, ep.body); rec.Code != ep.okStatus {
					t.Errorf("%s %s → %d, want %d; body: %s", ep.method, ep.path, rec.Code, ep.okStatus, rec.Body.String())
				}
			}
		})
	}
}

func TestViewerReadsButCannotWrite(t *testing.T) {
	w := newWorld(t)
	before := w.snapshot()
	for _, ep := range w.endpoints() {
		rec := w.call(w.victor, ep.method, ep.path, ep.body)
		switch {
		case !ep.write && rec.Code != ep.okStatus:
			t.Errorf("read %s %s → %d, want %d", ep.method, ep.path, rec.Code, ep.okStatus)
		case ep.write && rec.Code != http.StatusForbidden:
			t.Errorf("write %s %s → %d, want 403; body: %s", ep.method, ep.path, rec.Code, rec.Body.String())
		case ep.write && errorOf(rec) != "You have view-only access to this workspace":
			t.Errorf("write %s %s: error %q", ep.method, ep.path, errorOf(rec))
		}
	}
	if w.snapshot() != before {
		t.Error("a viewer's refused write changed stored data")
	}
}

func TestMemberOfAnotherWorkspaceSeesAndChangesNothing(t *testing.T) {
	w := newWorld(t)
	before := w.snapshot()
	for _, ep := range w.endpoints() {
		rec := w.call(w.mallory, ep.method, ep.path, ep.body)
		body := rec.Body.String()
		if strings.Contains(body, "Acme") || strings.Contains(body, "acme") {
			t.Errorf("%s %s shows Acme's data to a member of Other: %s", ep.method, ep.path, body)
		}
		// Calls that name one of Acme's things must not find it.
		named := strings.Contains(ep.path, w.request) || strings.Contains(ep.path, w.collection) || strings.Contains(ep.path, w.environment)
		// (DELETE answers 204 whether or not anything was there, and a
		// request's examples list is simply empty; the snapshot below proves
		// nothing was deleted.)
		if strings.HasSuffix(ep.path, "/examples") && ep.method == "GET" && strings.TrimSpace(body) == "[]" {
			continue
		}
		if named && ep.method != "DELETE" && rec.Code != http.StatusNotFound {
			t.Errorf("%s %s → %d, want 404; body: %s", ep.method, ep.path, rec.Code, body)
		}
	}
	// Mallory's own creations went to Other; nothing of Acme's changed.
	if n := w.count(`SELECT count(*) FROM requests WHERE workspace_id::text = $1`, w.other); n != 2 {
		t.Errorf("%d requests in Other, want the 2 mallory made (one created, one imported)", n)
	}
	w.exec(`DELETE FROM requests WHERE workspace_id::text = $1`, w.other)
	w.exec(`DELETE FROM collections WHERE workspace_id::text = $1`, w.other)
	w.exec(`DELETE FROM environments WHERE workspace_id::text = $1`, w.other)
	if w.snapshot() != before {
		t.Error("a member of another workspace changed Acme's data")
	}
	// A request can't be put in another workspace's collection either.
	want(t, w.call(w.mallory, "POST", "/api/requests", map[string]any{"name": "x", "collectionId": w.collection}), http.StatusBadRequest)
}

func TestSomeoneInNoWorkspace(t *testing.T) {
	w := newWorld(t)
	before := w.snapshot()
	for _, ep := range w.endpoints() {
		rec := w.call(w.nomad, ep.method, ep.path, ep.body)
		if rec.Code != http.StatusForbidden || errorOf(rec) != "You're not a member of any workspace" {
			t.Errorf("%s %s → %d %q, want 403", ep.method, ep.path, rec.Code, errorOf(rec))
		}
	}
	if w.snapshot() != before {
		t.Error("someone in no workspace changed stored data")
	}
	// They can still list (no) workspaces, and make one.
	var list []struct{ ID string }
	decode(t, w.call(w.nomad, "GET", "/api/workspaces", nil), http.StatusOK, &list)
	if len(list) != 0 {
		t.Errorf("workspaces: %+v", list)
	}
}

// Preferences belong to the user, not to a workspace: someone in no
// workspace can read and save their own, and only their own.
func TestPreferencesWithoutWorkspace(t *testing.T) {
	w := newWorld(t)
	csrf := "X-Requested-With: requara"
	w.exec(`UPDATE users SET prefs = '{"theme":"light"}' WHERE id = 'olivia'`)

	var saved map[string]any
	decode(t, w.call(w.nomad, "PATCH", "/api/me/preferences", map[string]any{"theme": "dark", "mcpAccess": true}, csrf), http.StatusOK, &saved)
	if saved["theme"] != "dark" || saved["mcpAccess"] != true {
		t.Errorf("PATCH answered %v", saved)
	}
	if n := w.count(`SELECT count(*) FROM users WHERE id = 'nomad' AND prefs->>'theme' = 'dark' AND prefs->>'mcpAccess' = 'true'`); n != 1 {
		t.Error("nomad's preferences weren't stored")
	}
	var me struct {
		Prefs map[string]any
	}
	decode(t, w.call(w.nomad, "GET", "/api/me", nil), http.StatusOK, &me)
	if me.Prefs["theme"] != "dark" {
		t.Errorf("GET /api/me prefs = %v", me.Prefs)
	}

	// Unknown keys and bad values are still refused.
	rec := w.call(w.nomad, "PATCH", "/api/me/preferences", map[string]any{"nope": 1}, csrf)
	want(t, rec, http.StatusBadRequest)
	if errorOf(rec) != "Unknown preference nope" {
		t.Errorf("error = %q", errorOf(rec))
	}
	want(t, w.call(w.nomad, "PATCH", "/api/me/preferences", map[string]any{"mcpAccess": "yes"}, csrf), http.StatusBadRequest)

	// Only the caller's own row changes; an id in the query is ignored.
	want(t, w.call(w.nomad, "PATCH", "/api/me/preferences?id=olivia", map[string]any{"theme": "system"}, csrf), http.StatusOK)
	if n := w.count(`SELECT count(*) FROM users WHERE id = 'olivia' AND prefs = '{"theme":"light"}'`); n != 1 {
		t.Error("nomad changed olivia's preferences")
	}

	// A member's save works as before, with the same answer shape.
	decode(t, w.call(w.olivia, "PATCH", "/api/me/preferences", map[string]any{"density": "compact"}, csrf), http.StatusOK, &saved)
	if saved["theme"] != "light" || saved["density"] != "compact" {
		t.Errorf("olivia's PATCH answered %v", saved)
	}

	// A full-access API key of someone in no workspace may save too; a
	// narrower key may not, as for anyone.
	full, narrow := "rk_test_nomad_full", "rk_test_nomad_narrow"
	w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('nomad', 'f', 'rk_test', 'aaaa', $1, '{"full access"}')`, hashToken(full))
	w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('nomad', 'n', 'rk_test', 'bbbb', $1, '{"collections:write"}')`, hashToken(narrow))
	want(t, w.call(full, "PATCH", "/api/me/preferences", map[string]any{"theme": "dark"}), http.StatusOK)
	want(t, w.call(narrow, "PATCH", "/api/me/preferences", map[string]any{"theme": "dark"}), http.StatusForbidden)

	// Workspace-scoped calls stay closed.
	for _, path := range []string{"/api/members", "/api/collections"} {
		rec := w.call(w.nomad, "GET", path, nil)
		if rec.Code != http.StatusForbidden || errorOf(rec) != "You're not a member of any workspace" {
			t.Errorf("GET %s → %d %q, want 403", path, rec.Code, errorOf(rec))
		}
	}
}

func TestXWorkspaceHeader(t *testing.T) {
	w := newWorld(t)
	// edith also joins a third workspace, as a viewer.
	third := w.workspace("Third")
	w.join(third, "edith", "viewer")
	w.exec(`INSERT INTO requests (workspace_id, name, method, url) VALUES ($1, 'Third request', 'GET', 'https://third.test')`, third)
	// see is the names of every request the caller's tree shows.
	see := func(token string, headers ...string) (out []string) {
		t.Helper()
		var tr tree
		decode(t, w.call(token, "GET", "/api/collections", nil, headers...), http.StatusOK, &tr)
		for _, c := range tr {
			for _, f := range c.Folders {
				for _, r := range f.Requests {
					out = append(out, r.Name)
				}
			}
		}
		return
	}

	t.Run("picks among the caller's own workspaces", func(t *testing.T) {
		same(t, "X-Workspace: Acme", see(w.edith, "X-Workspace: "+w.acme), []string{"Acme request"})
		same(t, "X-Workspace: Third", see(w.edith, "X-Workspace: "+third), []string{"Third request"})
		// The role is the one held in the chosen workspace.
		want(t, w.call(w.edith, "POST", "/api/requests", map[string]any{"name": "n"}, "X-Workspace: "+third), http.StatusForbidden)
		want(t, w.call(w.edith, "POST", "/api/requests", map[string]any{"name": "n"}, "X-Workspace: "+w.acme), http.StatusCreated)
		// One workspace's ids don't resolve under the other.
		want(t, w.call(w.edith, "GET", "/api/requests/"+w.request, nil, "X-Workspace: "+third), http.StatusNotFound)
	})

	t.Run("without the header: the saved preference, else the first joined", func(t *testing.T) {
		same(t, "no header", see(w.edith), []string{"Acme request", "n"})
		w.exec(`UPDATE users SET prefs = jsonb_build_object('workspaceId', $1::text) WHERE id = 'edith'`, third)
		same(t, "preference Third", see(w.edith), []string{"Third request"})
		same(t, "the header wins over the preference", see(w.edith, "X-Workspace: "+w.acme), []string{"Acme request", "n"})
	})

	t.Run("a preference for a workspace since left falls back to the first joined", func(t *testing.T) {
		w.exec(`DELETE FROM members WHERE workspace_id::text = $1 AND user_id = 'edith'`, third)
		same(t, "stale preference", see(w.edith), []string{"Acme request", "n"})
		// Named in the header, the same workspace is refused.
		want(t, w.call(w.edith, "GET", "/api/collections", nil, "X-Workspace: "+third), http.StatusForbidden)
		w.exec(`UPDATE users SET prefs = '{}' WHERE id = 'edith'`)
	})

	const notAMember = "You're not a member of that workspace"
	refused := func(t *testing.T, rec *httptest.ResponseRecorder, what string) {
		t.Helper()
		if rec.Code != http.StatusForbidden || errorOf(rec) != notAMember {
			t.Errorf("%s → %d %s, want 403 %q", what, rec.Code, rec.Body.String(), notAMember)
		}
	}

	t.Run("naming a workspace the caller is not in is refused", func(t *testing.T) {
		before := w.snapshot()
		for _, ep := range w.endpoints() {
			refused(t, w.call(w.mallory, ep.method, ep.path, ep.body, "X-Workspace: "+w.acme), ep.method+" "+ep.path)
		}
		// Nothing was read or written: not in Acme, and not in mallory's own
		// workspace either.
		if w.snapshot() != before {
			t.Error("a refused X-Workspace call changed stored data")
		}
		if n := w.count(`SELECT count(*) FROM requests WHERE workspace_id::text = $1`, w.other); n != 0 {
			t.Errorf("%d requests landed in the caller's own workspace", n)
		}
		// The calls that need no workspace are refused too when they name one.
		for _, path := range []string{"/api/me", "/api/workspaces", "/api/instance"} {
			refused(t, w.call(w.mallory, "GET", path, nil, "X-Workspace: "+w.acme), "GET "+path)
			refused(t, w.call(w.nomad, "GET", path, nil, "X-Workspace: "+w.acme), "nomad GET "+path)
			if path != "/api/me" { // needs the sign-in providers, which this harness has none of
				want(t, w.call(w.nomad, "GET", path, nil), http.StatusOK)
			}
		}
		refused(t, w.call(w.nomad, "GET", "/api/collections", nil, "X-Workspace: "+w.acme), "nomad")
	})

	t.Run("a value that is not a workspace id is refused", func(t *testing.T) {
		before := w.snapshot()
		for _, junk := range []string{"not-an-id", "' OR 1=1 --", "Other", "00000000-0000-0000-0000-000000000000", w.other + "x"} {
			refused(t, w.call(w.mallory, "GET", "/api/collections", nil, "X-Workspace: "+junk), "GET with "+junk)
			refused(t, w.call(w.mallory, "POST", "/api/requests", map[string]any{"name": "x"}, "X-Workspace: "+junk), "POST with "+junk)
		}
		if w.snapshot() != before {
			t.Error("a refused X-Workspace call changed stored data")
		}
	})

	t.Run("an API key and a browser session are held to the same rule", func(t *testing.T) {
		const key = "rk_test-mallory-key"
		w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('mallory', 'ci', 'rk_test', '-key', $1, '{"full access"}')`, hashToken(key))
		refused(t, w.call(key, "POST", "/api/requests", map[string]any{"name": "x"}, "X-Workspace: "+w.acme), "API key")
		want(t, w.call(key, "POST", "/api/requests", map[string]any{"name": "by key"}, "X-Workspace: "+strings.ToUpper(w.other)), http.StatusCreated)

		const cookie = "browser-session-of-mallory"
		w.exec(`INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, 'mallory', '', now() + interval '1 hour')`, hashToken(cookie))
		browser := func(ws string) *httptest.ResponseRecorder {
			req := httptest.NewRequest("POST", "/api/requests", strings.NewReader(`{"name":"by cookie"}`))
			req.AddCookie(&http.Cookie{Name: sessionCookie, Value: cookie})
			req.Header.Set("X-Requested-With", "requara")
			req.Header.Set("X-Workspace", ws)
			rec := httptest.NewRecorder()
			w.h.ServeHTTP(rec, req)
			return rec
		}
		refused(t, browser(w.acme), "browser session")
		want(t, browser(w.other), http.StatusCreated)
		if n := w.count(`SELECT count(*) FROM requests WHERE workspace_id::text = $1 AND name IN ('x', 'by key', 'by cookie')`, w.acme); n != 0 {
			t.Errorf("%d requests were created in Acme by someone who is not a member", n)
		}
	})
}

func TestAdminTokenIsNotAWorkspaceSignIn(t *testing.T) {
	w := newWorld(t)
	const token = adminTokenPrefix + "test-admin-token"
	w.exec(`INSERT INTO admin_tokens (name, prefix, last4, hash, created_by) VALUES ('ci', 'sa_test', 'oken', $1, 'olivia')`, hashToken(token))
	rec := w.call(token, "GET", "/api/collections", nil)
	want(t, rec, http.StatusForbidden)
	if !strings.Contains(errorOf(rec), "Admin tokens work only with") {
		t.Errorf("error = %q", errorOf(rec))
	}
	want(t, w.call(token, "DELETE", "/api/requests/"+w.request, nil), http.StatusForbidden)
	want(t, w.call(w.olivia, "GET", "/api/requests/"+w.request, nil), http.StatusOK)
}

func TestAPIKeyScopes(t *testing.T) {
	w := newWorld(t)
	key := func(name string, scopes ...string) string {
		token := "rk_test_" + name
		w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('edith', $1, 'rk_test', 'xxxx', $2, $3)`, name, hashToken(token), scopes)
		return token
	}
	read, write, full := key("read", "collections:read"), key("write", "collections:write"), key("full", "full access")

	want(t, w.call(read, "GET", "/api/requests/"+w.request, nil), http.StatusOK)
	rec := w.call(read, "POST", "/api/requests", map[string]any{"name": "n"})
	want(t, rec, http.StatusForbidden)
	if !strings.Contains(errorOf(rec), "scope") {
		t.Errorf("error = %q", errorOf(rec))
	}
	want(t, w.call(read, "POST", "/api/requests/"+w.request+"/send", nil), http.StatusForbidden) // needs runs:write
	want(t, w.call(write, "GET", "/api/requests/"+w.request, nil), http.StatusForbidden)
	want(t, w.call(write, "POST", "/api/collections", map[string]any{"name": "By key"}), http.StatusCreated)
	want(t, w.call(full, "GET", "/api/environments", nil), http.StatusOK)
	// A key acts as its owner: no CSRF header needed, and no key or session management.
	want(t, w.call(full, "GET", "/api/me/keys", nil), http.StatusForbidden)

	w.exec(`UPDATE api_keys SET revoked_at = now() WHERE name = 'full'`)
	want(t, w.call(full, "GET", "/api/environments", nil), http.StatusUnauthorized)
	w.exec(`UPDATE api_keys SET expires_at = now() - interval '1 minute' WHERE name = 'read'`)
	want(t, w.call(read, "GET", "/api/requests/"+w.request, nil), http.StatusUnauthorized)
}

// TestAPIKeyScopesAreIndependent sends the environment and History calls with
// a key for each scope on its own: only the scope the call needs lets it in.
func TestAPIKeyScopesAreIndependent(t *testing.T) {
	w := newWorld(t)
	type call struct {
		method, path string
		body         any
		needs        string
		ok           int
	}
	vars := []map[string]any{{"key": "acme_var", "value": "acme-value", "enabled": true}}
	calls := func(scope string) []call {
		return []call{
			{"GET", "/api/environments", nil, "environments:read", http.StatusOK},
			{"GET", "/api/environments/" + w.environment + "/variables", nil, "environments:read", http.StatusOK},
			{"POST", "/api/environments", map[string]any{"name": "By " + scope}, "environments:write", http.StatusCreated},
			{"PUT", "/api/environments/" + w.environment + "/variables", vars, "environments:write", http.StatusOK},
			{"GET", "/api/history", nil, "history:read", http.StatusOK},
		}
	}
	for _, scope := range []string{"collections:read", "collections:write", "environments:read", "environments:write", "history:read"} {
		token := "rk_test_" + strings.ReplaceAll(scope, ":", "_")
		w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('edith', $1, 'rk_test', 'xxxx', $2, $3)`,
			scope, hashToken(token), []string{scope})
		for _, c := range calls(scope) {
			status := http.StatusForbidden
			if c.needs == scope {
				status = c.ok
			}
			if rec := w.call(token, c.method, c.path, c.body); rec.Code != status {
				t.Errorf("key with only %s: %s %s = %d, want %d (%s)", scope, c.method, c.path, rec.Code, status, rec.Body.String())
			}
		}
	}
}

// TestCreateKeyWithEachScope creates a key through the API with each scope on
// its own, and checks the environment and History keys work for a call their
// scope covers.
func TestCreateKeyWithEachScope(t *testing.T) {
	w := newWorld(t)
	session := w.edith // a session token: keys are made from a signed-in session
	newKey := func(scope string) string {
		t.Helper()
		var out struct {
			Key    string
			APIKey struct{ Scopes []string }
		}
		decode(t, w.call(session, "POST", "/api/me/keys", map[string]any{"name": "key " + scope, "scopes": []string{scope}}), http.StatusCreated, &out)
		same(t, scope+" scopes", out.APIKey.Scopes, []string{scope})
		return out.Key
	}
	for _, scope := range validScopes {
		newKey(scope)
	}
	want(t, w.call(newKey("environments:read"), "GET", "/api/environments", nil), http.StatusOK)
	want(t, w.call(newKey("environments:write"), "PATCH", "/api/environments/"+w.environment, map[string]any{"name": "Renamed by key"}), http.StatusNoContent)
	want(t, w.call(newKey("history:read"), "GET", "/api/history", nil), http.StatusOK)

	want(t, w.call(session, "POST", "/api/me/keys", map[string]any{"name": "bad", "scopes": []string{"environments:delete"}}), http.StatusBadRequest)
}

func TestKeyAllows(t *testing.T) {
	cases := []struct {
		scope        string
		method, path string
		want         bool
	}{
		{"collections:read", "GET", "/api/collections", true},
		{"collections:read", "DELETE", "/api/requests/1", false},
		{"collections:write", "DELETE", "/api/requests/1", true},
		{"collections:write", "GET", "/api/collections", false},
		{"collections:write", "POST", "/api/requests/1/send", false},
		{"runs:write", "POST", "/api/requests/1/send", true},
		{"runs:write", "POST", "/api/collections/1/run", true},
		{"runs:write", "GET", "/api/collections", false},
		{"metrics:read", "GET", "/api/history", true},
		{"collections:read", "GET", "/api/mocks/calls", true},
		{"collections:read", "DELETE", "/api/mocks/1", false},
		{"collections:write", "DELETE", "/api/mocks/1", true},
		{"metrics:read", "GET", "/api/environments", false},
		{"collections:write", "PATCH", "/api/me/preferences", false},
		{"full access", "PATCH", "/api/me/preferences", true},
		{"full access", "POST", "/api/requests/1/send", true},
		{"", "GET", "/api/collections", false},
		{"environments:read", "GET", "/api/environments", true},
		{"environments:read", "GET", "/api/collections", false},
		{"environments:read", "PUT", "/api/environments/1/variables", false},
		{"environments:write", "DELETE", "/api/environments/1", true},
		{"environments:write", "POST", "/api/requests", false},
		{"environments:write", "PATCH", "/api/environments/1/variables", true},
		{"environments:write", "GET", "/api/environments", false},
		{"history:read", "GET", "/api/history", true},
		{"history:read", "GET", "/api/history/1", true},
		{"history:read", "GET", "/api/environments", false},
		{"history:read", "DELETE", "/api/history", false},
		{"collections:read", "DELETE", "/api/history", false},
		// Each scope stands on its own (#394): collections:* reaches neither
		// environments nor History.
		{"collections:read", "GET", "/api/environments", false},
		{"collections:read", "GET", "/api/environments/1/variables", false},
		{"collections:read", "GET", "/api/history", false},
		{"collections:read", "GET", "/api/history/1", false},
		{"collections:write", "POST", "/api/environments", false},
		{"collections:write", "PATCH", "/api/environments/1", false},
		{"collections:write", "PUT", "/api/environments/1/variables", false},
		{"collections:write", "DELETE", "/api/environments/1", false},
	}
	for _, c := range cases {
		r, _ := http.NewRequest(c.method, c.path, nil)
		if got := keyAllows([]string{c.scope}, r); got != c.want {
			t.Errorf("%q %s %s = %v, want %v", c.scope, c.method, c.path, got, c.want)
		}
	}
}
