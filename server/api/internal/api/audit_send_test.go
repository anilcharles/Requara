package api

import (
	"net/http"
	"testing"
)

// A send whose scripts change variables is audited with the names only;
// saving it to History is not. Through MCP, a send with no handler row
// gets one request.sent row.
func TestSendVariableWritesAreAudited(t *testing.T) {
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

	// MCP: a plain send has no handler row, so MCP records it.
	token := "rk_test_send_audit"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	want(t, e.call(token, "POST", "/api/requests/"+plain.ID+"/send", nil, "X-Requara-Client: mcp"), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='request.sent' AND target_id=$1 AND details->>'client'='mcp'`, plain.ID); n != 1 {
		t.Errorf("mcp send audit rows = %d, want 1", n)
	}

	// MCP: a send whose scripts change variables keeps its variable rows
	// and still gets its one request.sent row.
	before = e.count(`SELECT count(*) FROM audit_events`)
	want(t, e.call(token, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"environmentId": env.ID}, "X-Requara-Client: mcp"), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events`); n != before+3 {
		t.Errorf("the MCP send added %d audit rows, want 3 (two variable rows, one request.sent)", n-before)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='request.sent' AND target_id=$1 AND details->>'client'='mcp'`, d.ID); n != 1 {
		t.Errorf("request.sent rows for the scripted MCP send = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action LIKE 'mcp.%'`); n != 0 {
		t.Errorf("mcp.* audit rows = %d, want 0", n)
	}
}

// A collection run through MCP leaves exactly one collection.run row marked
// client=mcp, also when its scripts set variables (those keep their own rows).
func TestMCPCollectionRunIsAuditedOnce(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	tg := newTarget(t)
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)
	want(t, e.call(owner, "POST", "/api/requests", map[string]any{"url": tg.URL + "/x", "collectionId": c.ID}), http.StatusCreated)
	token := "rk_test_run_audit"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	runRows := func() int {
		return e.count(`SELECT count(*) FROM audit_events WHERE action='collection.run' AND target_id=$1 AND details->>'client'='mcp'`, c.ID)
	}

	want(t, e.call(token, "POST", "/api/collections/"+c.ID+"/run", nil, "X-Requara-Client: mcp"), http.StatusOK)
	if n := runRows(); n != 1 {
		t.Errorf("collection.run rows after a plain run = %d, want 1", n)
	}

	want(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/y", "collectionId": c.ID, "postScript": `pm.collectionVariables.set("cursor", "value-1");`,
	}), http.StatusCreated)
	want(t, e.call(token, "POST", "/api/collections/"+c.ID+"/run", nil, "X-Requara-Client: mcp"), http.StatusOK)
	if n := runRows(); n != 2 {
		t.Errorf("collection.run rows after a run whose script sets a variable = %d, want 2 (one per run)", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='collection.variables_set_by_script' AND target_id=$1`, c.ID); n != 1 {
		t.Errorf("collection variable rows = %d, want 1", n)
	}

	// A web run is not audited as a run.
	want(t, e.call(owner, "POST", "/api/collections/"+c.ID+"/run", nil), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='collection.run'`); n != 2 {
		t.Errorf("collection.run rows after a web run = %d, want 2", n)
	}
}

// MCP fallback rows are named like the handlers' rows, from the URL.
func TestMCPActionNames(t *testing.T) {
	p := &Principal{UserID: "u1"}
	for _, c := range []struct {
		method, path, action, targetType, id string
		call                                 bool
	}{
		{"POST", "/api/requests/r1/send", "request.sent", "request", "r1", true},
		{"POST", "/api/collections/c1/run", "collection.run", "collection", "c1", true},
		{"PATCH", "/api/environments/e1/variables", "environment.variables_changed", "environment", "e1", false},
		{"PUT", "/api/environments/e1/variables", "environment.variables_changed", "environment", "e1", false},
		{"POST", "/api/collections/import", "collection.imported", "collection", "", false},
		{"PATCH", "/api/me/preferences", "account.preferences_changed", "user", "u1", false},
		{"POST", "/api/requests/r1/examples", "example.created", "example", "", false},
		{"PUT", "/api/requests/r1", "request.updated", "request", "r1", false},
		{"DELETE", "/api/collections/c1", "collection.deleted", "collection", "c1", false},
		{"POST", "/api/environments", "environment.created", "environment", "", false},
		{"PATCH", "/api/collections/c1", "collection.renamed", "collection", "c1", false},
		{"POST", "/api/members/invite", "invite.created", "invite", "", false},
		{"DELETE", "/api/members/invite", "invite.revoked", "invite", "", false},
		{"PATCH", "/api/members/m1", "member.role_set", "user", "m1", false},
		{"DELETE", "/api/members/m1", "member.removed", "user", "m1", false},
		{"DELETE", "/api/members/u1", "member.left", "user", "u1", false},
		{"PUT", "/api/admin/workspaces/w1/members/m1", "member.role_set", "user", "m1", false},
		{"DELETE", "/api/admin/workspaces/w1/members/m1", "member.removed", "user", "m1", false},
		{"DELETE", "/api/admin/workspaces/w1/members/u1", "member.removed", "user", "u1", false},
		{"DELETE", "/api/cookies", "cookies.deleted", "cookie", "", false},
		{"POST", "/api/oauth2/token", "oauth2.token_requested", "oauth2", "", false},
		{"POST", "/api/oauth2/authorize", "oauth2.authorize_requested", "oauth2", "", false},
	} {
		action, targetType, id, call := mcpAction(c.method, c.path, p)
		if action != c.action || targetType != c.targetType || id != c.id || call != c.call {
			t.Errorf("%s %s = %q %q %q %v, want %q %q %q %v", c.method, c.path, action, targetType, id, call, c.action, c.targetType, c.id, c.call)
		}
	}
}

// Cookie deletes are audited only when something was deleted, without
// values; clearing the whole jar says so.
func TestCookieDeletesAreAudited(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	for _, c := range []struct{ domain, name string }{{"example.com", "sid"}, {"example.com", "theme"}, {"other.test", "id"}} {
		e.exec(`INSERT INTO cookies (workspace_id, user_id, domain, path, name, value) VALUES ($1, 'olivia', $2, '/', $3, 'value-cookie')`, ws, c.domain, c.name)
	}
	rows := func() int { return e.count(`SELECT count(*) FROM audit_events WHERE action='cookies.deleted'`) }

	// Nothing matches: no row.
	want(t, e.call(owner, "DELETE", "/api/cookies?domain=nowhere.test", nil), http.StatusNoContent)
	if n := rows(); n != 0 {
		t.Errorf("a delete that matched nothing added %d rows", n)
	}

	want(t, e.call(owner, "DELETE", "/api/cookies?domain=example.com&path=/&name=sid", nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='cookies.deleted' AND details->>'domain'='example.com' AND details->>'path'='/' AND details->>'name'='sid' AND NOT details ? 'all'`); n != 1 {
		t.Errorf("cookie delete audit rows = %d, want 1", n)
	}

	want(t, e.call(owner, "DELETE", "/api/cookies", nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='cookies.deleted' AND (details->>'all')::boolean AND (details->>'count')::int = 2`); n != 1 {
		t.Errorf("clear-all audit rows = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE details::text LIKE '%value-cookie%'`); n != 0 {
		t.Errorf("%d audit rows hold a cookie value", n)
	}
	// The jar is empty now: clearing it again adds nothing.
	want(t, e.call(owner, "DELETE", "/api/cookies", nil), http.StatusNoContent)
	if n := rows(); n != 2 {
		t.Errorf("cookies.deleted rows = %d, want 2", n)
	}
}

// When storing a script's variables stops part-way, the names stored
// before the error are still audited, as a failure.
func TestPartialScriptVariableWriteIsAudited(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	tg := newTarget(t)
	env := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	want(t, e.call(owner, "PUT", "/api/environments/"+env+"/variables", []map[string]any{
		{"key": "b_token", "value": "old", "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/x", "postScript": `pm.environment.set("a_plain", "value-a"); pm.environment.set("b_token", "value-b");`,
	}), http.StatusCreated, &d)

	// a_plain is stored first (sorted); b_token needs OpenBao to encrypt,
	// which it refuses.
	e.bao.Fail("transit/encrypt/", http.StatusForbidden)
	want(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"environmentId": env}), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM env_vars WHERE env_id::text=$1 AND key='a_plain'`, env); n != 1 {
		t.Fatalf("a_plain stored = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_set_by_script' AND target_id=$1
		AND outcome='failure' AND details->'variables' = '["a_plain"]'`, env); n != 1 {
		t.Errorf("partial variable audit rows = %d, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='environment.variables_set_by_script' AND outcome='success'`); n != 0 {
		t.Errorf("%d rows claim success", n)
	}
}

// A monitor run acts as its creator; its variable rows say they came from
// the monitor.
func TestMonitorScriptVariableWritesAreMarked(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	tg := newTarget(t)
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)
	want(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/x", "collectionId": c.ID, "postScript": `pm.collectionVariables.set("cursor", "value-1");`,
	}), http.StatusCreated)
	var m struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/monitors", map[string]any{"name": "M", "target": c.ID}), http.StatusCreated, &m)
	want(t, e.call(owner, "POST", "/api/monitors/"+m.ID+"/run", nil), http.StatusOK)
	if n := e.count(`SELECT count(*) FROM audit_events WHERE action='collection.variables_set_by_script' AND target_id=$1
		AND actor_id='olivia' AND details->>'source'='monitor' AND details->>'monitorId'=$2`, c.ID, m.ID); n != 1 {
		t.Errorf("monitor variable audit rows = %d, want 1", n)
	}
}
