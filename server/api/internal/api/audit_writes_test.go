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
	if n := w.count(`SELECT count(*) FROM audit_events WHERE target_id=$1`, d.ID); n != 1 {
		t.Errorf("audit events for one MCP create = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action LIKE 'mcp.%'`); n != 0 {
		t.Errorf("mcp.* audit events = %d, want 0", n)
	}

	// MCP update and delete: one general row each.
	want(t, w.call(token, "PATCH", "/api/collections/"+w.collection, map[string]any{"name": "Via MCP"}, "X-Requara-Client: mcp"), http.StatusNoContent)
	want(t, w.call(token, "DELETE", "/api/requests/"+d.ID, nil, "X-Requara-Client: mcp"), http.StatusNoContent)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE target_id=$1 AND details->>'client'='mcp'`, w.collection); n != 1 {
		t.Errorf("audit events for one MCP rename = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE target_id=$1`, d.ID); n != 2 {
		t.Errorf("audit events for the MCP request after create and delete = %d, want 2", n)
	}

	// An MCP delete that changes nothing adds no row, as for any client.
	before = w.count(`SELECT count(*) FROM audit_events`)
	want(t, w.call(token, "DELETE", "/api/requests/00000000-0000-0000-0000-000000000000", nil, "X-Requara-Client: mcp"), http.StatusNoContent)
	if after := w.count(`SELECT count(*) FROM audit_events`); after != before {
		t.Errorf("an MCP no-op delete added %d audit rows", after-before)
	}

	// An MCP write that fails gets one general row with outcome failure.
	want(t, w.call(token, "PATCH", "/api/collections/00000000-0000-0000-0000-000000000000", map[string]any{"name": "X"}, "X-Requara-Client: mcp"), http.StatusNotFound)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='collection.renamed' AND outcome='failure' AND target_id='00000000-0000-0000-0000-000000000000' AND details->>'client'='mcp'`); n != 1 {
		t.Errorf("failed MCP write audit rows = %d, want 1", n)
	}
	// The failed rename and the successful one share one action name (#523).
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='collection.renamed' AND target_id=$1 AND details->>'client'='mcp'`, w.collection); n != 1 {
		t.Errorf("successful MCP rename rows named collection.renamed = %d, want 1", n)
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

// Writes to environments, mocks, monitors and APIs are audited too. An
// environment's rows name the variables that changed, never their values.
func TestMoreWritesAreAudited(t *testing.T) {
	w := newWorld(t)
	token := "rk_test_audit_more"
	var keyID string
	if err := w.db.QueryRow(t.Context(), `INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('edith', 'ci', 'rk_test', 'xxxx', $1, '{"full access"}') RETURNING id::text`, hashToken(token)).Scan(&keyID); err != nil {
		t.Fatal(err)
	}
	const secret = "s3cr3t-value-never-logged"
	const plain = "plain-value-never-logged"

	var env, api, mock, mon struct{ ID string }
	decode(t, w.call(token, "POST", "/api/environments", map[string]any{"name": "Audited"}), http.StatusCreated, &env)
	want(t, w.call(token, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "API_TOKEN", "value": secret, "kind": "secret", "enabled": true},
		{"key": "OLD", "value": plain, "enabled": true},
	}), http.StatusOK)
	want(t, w.call(token, "PATCH", "/api/environments/"+env.ID+"/variables", map[string]any{
		"secrets": map[string]string{"API_TOKEN": secret + "2"}, "set": map[string]string{"HOST": plain}, "remove": []string{"OLD"},
	}), http.StatusOK)
	want(t, w.call(token, "PATCH", "/api/environments/"+env.ID+"/variables", map[string]any{
		"rename": map[string]string{"HOST": "BASE_HOST"},
	}), http.StatusOK)
	want(t, w.call(token, "PATCH", "/api/environments/"+env.ID, map[string]any{"name": "Audited 2"}), http.StatusNoContent)

	var imported struct{ ID string }
	body, ct := importForm(t, "file", []byte(`{"openapi":"3.0.0","info":{"title":"Imported pets","version":"1.0.0"},"paths":{"/pets":{"get":{"responses":{"200":{"description":"ok"}}}}}}`))
	decode(t, w.upload(token, body, ct), http.StatusCreated, &imported)

	decode(t, w.call(token, "POST", "/api/apis", map[string]any{"name": "Pets", "startFrom": "template"}), http.StatusCreated, &api)
	var ops []struct{ Key string }
	decode(t, w.call(token, "GET", "/api/apis/"+api.ID+"/operations", nil), http.StatusOK, &ops)
	if len(ops) == 0 {
		t.Fatal("template API has no operations")
	}
	want(t, w.call(token, "PUT", "/api/apis/"+api.ID+"/operation", map[string]any{"key": ops[0].Key, "summary": "Edited"}), http.StatusOK)
	// A published version to go back to (publishing has its own audit row, unchanged here).
	w.exec(`INSERT INTO api_versions (api_id, version, spec, changes, published_by) SELECT id, 'v1.0.0', draft_spec, '[]', 'edith' FROM apis WHERE id::text = '` + api.ID + `'`)
	want(t, w.call(token, "POST", "/api/apis/"+api.ID+"/discard", nil), http.StatusNoContent)

	decode(t, w.call(token, "POST", "/api/mocks", map[string]any{"apiId": api.ID, "name": "Pets mock"}), http.StatusCreated, &mock)
	want(t, w.call(token, "PATCH", "/api/mocks/"+mock.ID, map[string]any{"enabled": false}), http.StatusNoContent)

	decode(t, w.call(token, "POST", "/api/monitors", map[string]any{"name": "M", "target": w.collection}), http.StatusCreated, &mon)
	want(t, w.call(token, "PATCH", "/api/monitors/"+mon.ID, map[string]any{"intervalMin": 30}), http.StatusNoContent)
	want(t, w.call(token, "POST", "/api/monitors/"+mon.ID+"/run", nil), http.StatusOK)

	want(t, w.call(token, "DELETE", "/api/mocks/"+mock.ID, nil), http.StatusNoContent)
	want(t, w.call(token, "DELETE", "/api/monitors/"+mon.ID, nil), http.StatusNoContent)
	want(t, w.call(token, "DELETE", "/api/environments/"+env.ID, nil), http.StatusNoContent)

	for _, a := range []struct {
		action, target string
		n              int
	}{
		{"environment.created", env.ID, 1}, {"environment.variables_changed", env.ID, 3},
		{"environment.updated", env.ID, 1}, {"environment.deleted", env.ID, 1},
		{"api.created", api.ID, 1}, {"api.imported", imported.ID, 1}, {"api.operation_updated", api.ID, 1}, {"api.discarded", api.ID, 1},
		{"mock.created", mock.ID, 1}, {"mock.updated", mock.ID, 1}, {"mock.deleted", mock.ID, 1},
		{"monitor.created", mon.ID, 1}, {"monitor.updated", mon.ID, 1}, {"monitor.run", mon.ID, 1}, {"monitor.deleted", mon.ID, 1},
	} {
		if n := w.count(`SELECT count(*) FROM audit_events WHERE action=$1 AND target_id=$2 AND actor_id='edith'
			AND details->>'apiKeyId'=$3 AND workspace_id IS NOT NULL`, a.action, a.target, keyID); n != a.n {
			t.Errorf("%s audit events with the key id = %d, want %d", a.action, n, a.n)
		}
	}
	// Variable names, never values.
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_changed' AND target_id=$1
		AND details->'changed' = '["API_TOKEN","OLD"]' AND NOT details ? 'removed'`, env.ID); n != 1 {
		t.Errorf("PUT variables audit rows naming the keys = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_changed' AND target_id=$1
		AND details->'changed' = '["API_TOKEN","HOST"]' AND details->'removed' = '["OLD"]'`, env.ID); n != 1 {
		t.Errorf("PATCH variables audit rows naming the keys = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_changed' AND target_id=$1
		AND details->'renamed' = '{"HOST":"BASE_HOST"}'`, env.ID); n != 1 {
		t.Errorf("PATCH variables audit rows naming the rename = %d, want 1", n)
	}
	if n := w.count(`SELECT count(*) FROM audit_events WHERE (SELECT a::text FROM audit_events a WHERE a.id = audit_events.id) LIKE '%never-logged%'`); n != 0 {
		t.Errorf("%d audit rows hold a variable value", n)
	}

	// Mock serving and reads are not audited.
	before := w.count(`SELECT count(*) FROM audit_events`)
	want(t, w.call(token, "GET", "/api/environments", nil), http.StatusOK)
	want(t, w.call(token, "GET", "/api/environments/"+w.environment+"/variables", nil), http.StatusOK)
	want(t, w.call(token, "GET", "/api/mocks", nil), http.StatusOK)
	want(t, w.call(token, "GET", "/api/monitors", nil), http.StatusOK)
	want(t, w.call(token, "GET", "/api/apis", nil), http.StatusOK)
	if after := w.count(`SELECT count(*) FROM audit_events`); after != before {
		t.Errorf("reads added %d audit events", after-before)
	}
}
