package api

import (
	"net/http"
	"testing"
)

// Changes to collections and requests are audited whichever client makes
// them; an API key's changes also name the key.
func TestWritesAreAudited(t *testing.T) {
	w := newWorld(t)
	token := "rk_test_audit"
	var keyID string
	if err := w.db.QueryRow(t.Context(), `INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('edith', 'ci', 'rk_test', 'xxxx', $1, '{"full access"}') RETURNING id::text`, hashToken(token)).Scan(&keyID); err != nil {
		t.Fatal(err)
	}

	// API key, no client header.
	var c struct{ ID string }
	decode(t, w.call(token, "POST", "/api/collections", map[string]any{"name": "By key"}), http.StatusCreated, &c)
	var d requestDoc
	decode(t, w.call(token, "POST", "/api/requests", map[string]any{"name": "r", "collectionId": c.ID}), http.StatusCreated, &d)
	want(t, w.call(token, "PATCH", "/api/collections/"+c.ID, map[string]any{"name": "Renamed"}), http.StatusNoContent)
	want(t, w.call(token, "DELETE", "/api/requests/"+d.ID, nil), http.StatusNoContent)
	for _, a := range []struct{ action, target string }{
		{"collection.created", c.ID}, {"request.created", d.ID}, {"collection.renamed", c.ID}, {"request.deleted", d.ID},
	} {
		if n := w.count(`SELECT count(*) FROM audit_events WHERE action=$1 AND target_id=$2 AND actor_id='edith'
			AND details->>'apiKeyId'=$3 AND workspace_id IS NOT NULL`, a.action, a.target, keyID); n != 1 {
			t.Errorf("%s audit events with the key id = %d, want 1", a.action, n)
		}
	}
	// Reads are not audited.
	before := w.count(`SELECT count(*) FROM audit_events`)
	want(t, w.call(token, "GET", "/api/collections", nil), http.StatusOK)
	if after := w.count(`SELECT count(*) FROM audit_events`); after != before {
		t.Errorf("a read added %d audit events", after-before)
	}

	// Session: audited as before, with no key id.
	want(t, w.call(w.edith, "DELETE", "/api/collections/"+c.ID, nil), http.StatusNoContent)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='collection.deleted' AND target_id=$1 AND actor_id='edith' AND NOT details ? 'apiKeyId'`, c.ID); n != 1 {
		t.Errorf("session delete audit events = %d, want 1", n)
	}

	// MCP: still marked.
	w.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'edith'`)
	decode(t, w.call(token, "POST", "/api/requests", map[string]any{"name": "m", "collectionId": w.collection}, "X-Requara-Client: mcp"), http.StatusCreated, &d)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='request.created' AND target_id=$1 AND details->>'client'='mcp' AND details->>'apiKeyId'=$2`, d.ID, keyID); n != 1 {
		t.Errorf("mcp request.created audit events = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='mcp.request.create' AND details->>'client'='mcp'`); n != 1 {
		t.Errorf("mcp.request.create audit events = %d, want 1", n)
	}
}

// A write that changes nothing adds no row.
func TestFailedWritesAreNotAudited(t *testing.T) {
	w := newWorld(t)
	missing := "00000000-0000-0000-0000-000000000000"
	before := w.count(`SELECT count(*) FROM audit_events`)
	want(t, w.call(w.edith, "PATCH", "/api/collections/"+missing, map[string]any{"name": "X"}), http.StatusNotFound)
	want(t, w.call(w.edith, "DELETE", "/api/collections/"+missing, nil), http.StatusNoContent)
	want(t, w.call(w.edith, "DELETE", "/api/requests/"+missing, nil), http.StatusNoContent)
	want(t, w.call(w.edith, "DELETE", "/api/examples/"+missing, nil), http.StatusNoContent)
	if after := w.count(`SELECT count(*) FROM audit_events`); after != before {
		t.Errorf("writes to missing ids added %d audit rows", after-before)
	}
}
