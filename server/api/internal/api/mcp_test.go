package api

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// Calls marked as MCP (X-Requara-Client: mcp) are refused until the user
// turns on the mcpAccess preference, and their changes are audited.
func TestMCPAccess(t *testing.T) {
	w := newWorld(t)
	token := "rk_test_mcp"
	w.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('edith', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	mcp := "X-Requara-Client: mcp"

	// Off by default: refused with a clear message, while plain key calls work.
	rec := w.call(token, "GET", "/api/collections", nil, mcp)
	want(t, rec, http.StatusForbidden)
	if !strings.Contains(errorOf(rec), "MCP access is off") {
		t.Errorf("error = %q", errorOf(rec))
	}
	want(t, w.call(token, "GET", "/api/collections", nil), http.StatusOK)
	want(t, w.call(w.edith, "PATCH", "/api/me/preferences", map[string]any{"mcpAccess": "yes"}, "X-Requested-With: requara"), http.StatusBadRequest)

	// On: the same calls work, and a change is audited as edith, marked MCP.
	want(t, w.call(w.edith, "PATCH", "/api/me/preferences", map[string]any{"mcpAccess": true}, "X-Requested-With: requara"), http.StatusOK)
	want(t, w.call(token, "GET", "/api/collections", nil, mcp), http.StatusOK)
	var made requestDoc
	decode(t, w.call(token, "POST", "/api/requests", map[string]any{"name": "via mcp", "collectionId": w.collection}, mcp), http.StatusCreated, &made)
	want(t, w.call(token, "DELETE", "/api/requests/"+w.request, nil, mcp), http.StatusNoContent)
	// One row per change: the handler's own, marked MCP; no mcp.* rows.
	if n := w.count(`SELECT count(*) FROM audit_events WHERE actor_id='edith' AND action='request.created' AND target_id=$1 AND details->>'client'='mcp'`, made.ID); n != 1 {
		t.Errorf("create audit events = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE actor_id='edith' AND action='request.deleted' AND target_id=$1 AND details->>'client'='mcp'`, w.request); n != 1 {
		t.Errorf("delete audit events = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE target_id IN ($1, $2) AND details->>'client'='mcp'`, made.ID, w.request); n != 2 {
		t.Errorf("audit events for the two MCP changes = %d, want 2", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action LIKE 'mcp.%'`); n != 0 {
		t.Errorf("mcp.* audit events = %d, want 0", n)
	}

	// Off again: refused again.
	want(t, w.call(w.edith, "PATCH", "/api/me/preferences", map[string]any{"mcpAccess": false}, "X-Requested-With: requara"), http.StatusOK)
	want(t, w.call(token, "GET", "/api/collections", nil, mcp), http.StatusForbidden)
}

func TestEnvironmentRenameAndDelete(t *testing.T) {
	w := newWorld(t)
	want(t, w.call(w.victor, "PATCH", "/api/environments/"+w.environment, map[string]any{"name": "x"}), http.StatusForbidden)
	want(t, w.call(w.edith, "PATCH", "/api/environments/"+w.environment, map[string]any{"name": " "}), http.StatusBadRequest)
	want(t, w.call(w.edith, "PATCH", "/api/environments/"+w.environment, map[string]any{"name": "Acme prod"}), http.StatusNoContent)
	if n := w.count(`SELECT count(*) FROM environments WHERE name='Acme prod'`); n != 1 {
		t.Errorf("renamed = %d", n)
	}
	want(t, w.call(w.mallory, "DELETE", "/api/environments/"+w.environment, nil), http.StatusNotFound)
	want(t, w.call(w.edith, "DELETE", "/api/environments/"+w.environment, nil), http.StatusNoContent)
	if n := w.count(`SELECT count(*) FROM env_vars WHERE env_id::text=$1`, w.environment); n != 0 {
		t.Errorf("variables left = %d", n)
	}
}

// What requara-cli mcp reaches (send_request, list_history, get_history)
// never shows a resolved secret value, even when the target echoes it back
// in its response headers and body.
func TestMCPNeverSeesASecretValue(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	const secret = "tok-mcp-9f8e7d6c"
	echo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		w.Header().Set("X-Echo", r.Header.Get("Authorization"))
		_, _ = w.Write([]byte(r.URL.RequestURI() + " " + r.Header.Get("X-Key") + " " + string(b)))
	}))
	defer echo.Close()

	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "tok", "value": secret, "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "echo", "method": "POST", "url": echo.URL + "/x?k={{tok}}",
		"headers":  []map[string]any{{"key": "X-Key", "value": "{{tok}}", "enabled": true}},
		"bodyMode": "raw", "body": `{"t":"{{tok}}"}`,
		"auth": map[string]any{"type": "bearer", "token": "{{tok}}"},
	}), http.StatusCreated, &d)

	token := "rk_test_mcp_secret"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	mcp := "X-Requara-Client: mcp"

	rec := e.call(token, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"environmentId": env.ID}, mcp)
	want(t, rec, http.StatusOK)
	var out sendOut
	decode(t, rec, http.StatusOK, &out)
	if out.Result.Status != 200 || !strings.Contains(out.Result.Body, "/x?k=") {
		t.Fatalf("the send didn't reach the echo target: %+v", out.Result)
	}
	if strings.Contains(rec.Body.String(), secret) {
		t.Errorf("send_request shows the secret: %s", rec.Body.String())
	}
	for _, path := range []string{"/api/history", "/api/history/" + out.HistoryID} {
		rec := e.call(token, "GET", path, nil, mcp)
		want(t, rec, http.StatusOK)
		if strings.Contains(rec.Body.String(), secret) {
			t.Errorf("%s shows the secret: %s", path, rec.Body.String())
		}
	}
	// Issue #363: the web UI's History is masked the same way now.
	if rec := e.call(owner, "GET", "/api/history/"+out.HistoryID, nil); strings.Contains(rec.Body.String(), secret) {
		t.Errorf("a web call's History shows the secret: %s", rec.Body.String())
	}
}
