package api

import (
	"net/http"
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
	want(t, w.call(token, "POST", "/api/requests", map[string]any{"name": "via mcp", "collectionId": w.collection}, mcp), http.StatusCreated)
	want(t, w.call(token, "DELETE", "/api/requests/"+w.request, nil, mcp), http.StatusNoContent)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE actor_id='edith' AND action='mcp.request.create' AND details->>'client'='mcp'`); n != 1 {
		t.Errorf("create audit events = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE actor_id='edith' AND action='mcp.request.delete' AND target_id=$1`, w.request); n != 1 {
		t.Errorf("delete audit events = %d, want 1", n)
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
