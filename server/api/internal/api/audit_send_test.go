package api

import (
	"net/http"
	"testing"
)

// A send whose scripts change variables is audited with the names only;
// saving it to History is not. Deleting cookies is audited without values.
// Through MCP, a send with no handler row still gets its mcp.* row.
func TestSendVariableWritesAndCookieDeletesAreAudited(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	tg := newTarget(t)
	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/x", "collectionId": c.ID,
		"postScript": `pm.environment.set("order_id", "value-env-123"); pm.collectionVariables.set("cursor", "value-col-456");`,
	}), http.StatusCreated, &d)
	before := e.count(`SELECT count(*) FROM audit_events`)
	want(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"environmentId": env.ID}), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_set_by_script' AND target_id=$1 AND details->'variables' = '["order_id"]'`, env.ID); n != 1 {
		t.Errorf("environment variable audit rows = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='collection.variables_set_by_script' AND target_id=$1 AND details->'variables' = '["cursor"]'`, c.ID); n != 1 {
		t.Errorf("collection variable audit rows = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events`); n != before+2 {
		t.Errorf("the send added %d audit rows, want 2 (History isn't audited)", n-before)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE details::text LIKE '%value-%'`); n != 0 {
		t.Errorf("%d audit rows hold a variable value", n)
	}

	// A send that changes nothing adds no row.
	var plain requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"url": tg.URL + "/y"}), http.StatusCreated, &plain)
	before = e.count(`SELECT count(*) FROM audit_events`)
	want(t, e.call(owner, "POST", "/api/requests/"+plain.ID+"/send", nil), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events`); n != before {
		t.Errorf("a plain send added %d audit rows", n-before)
	}

	want(t, e.call(owner, "DELETE", "/api/cookies?domain=example.com&path=/&name=sid", nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='cookies.deleted' AND details->>'domain'='example.com' AND details->>'path'='/' AND details->>'name'='sid' AND NOT details ? 'value'`); n != 1 {
		t.Errorf("cookie delete audit rows = %d, want 1", n)
	}

	// MCP: a plain send has no handler row, so MCP records it.
	token := "rk_test_send_audit"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	want(t, e.call(token, "POST", "/api/requests/"+plain.ID+"/send", nil, "X-Requara-Client: mcp"), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='mcp.request.send' AND target_id=$1`, plain.ID); n != 1 {
		t.Errorf("mcp send audit rows = %d, want 1", n)
	}
}
