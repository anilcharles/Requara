package api

import (
	"net/http"
	"testing"
)

func TestDeleteMock(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	var apiID string
	e.scan(&apiID, `INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1, 'Payments', 'payments', '{}') RETURNING id::text`, ws)
	var out struct{ ID, URL string }
	decode(t, e.call(owner, "POST", "/api/mocks", map[string]any{"apiId": apiID, "name": "Pay"}), http.StatusCreated, &out)
	e.exec(`INSERT INTO mock_calls (mock_id, method, path, status) VALUES ($1, 'GET', '/x', 200)`, out.ID)

	// Another workspace's member can't touch it; neither can a viewer.
	other := e.workspace("Other")
	e.user("oscar")
	e.join(other, "oscar", "owner")
	want(t, e.call(e.session("oscar"), "DELETE", "/api/mocks/"+out.ID, nil), http.StatusNotFound)
	e.user("vera")
	e.join(ws, "vera", "viewer")
	if rec := e.call(e.session("vera"), "DELETE", "/api/mocks/"+out.ID, nil); rec.Code == http.StatusNoContent {
		t.Errorf("viewer deleted a mock server")
	}

	want(t, e.call(owner, "DELETE", "/api/mocks/"+out.ID, nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM mock_servers WHERE id::text=$1`, out.ID); n != 0 {
		t.Errorf("mock server still there")
	}
	if n := e.count(`SELECT count(*) FROM mock_calls WHERE mock_id::text=$1`, out.ID); n != 0 {
		t.Errorf("%d recorded calls left", n)
	}
	want(t, e.call(owner, "GET", "/mock/pay/x", nil), http.StatusNotFound)
	want(t, e.call(owner, "DELETE", "/api/mocks/"+out.ID, nil), http.StatusNotFound)
}

// Issue #994: a name that is sent is trimmed and may not be blank.
func TestRenameMock(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	var apiID string
	e.scan(&apiID, `INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1, 'Payments', 'payments', '{}') RETURNING id::text`, ws)
	var out struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/mocks", map[string]any{"apiId": apiID, "name": "Pay"}), http.StatusCreated, &out)
	name := func() (n string) {
		e.scan(&n, `SELECT name FROM mock_servers WHERE id::text=$1`, out.ID)
		return n
	}
	for _, blank := range []string{"", "   "} {
		rec := e.call(owner, "PATCH", "/api/mocks/"+out.ID, map[string]any{"name": blank, "enabled": false})
		want(t, rec, http.StatusBadRequest)
		if errorOf(rec) != "Give the mock server a name" || name() != "Pay" {
			t.Errorf("%q: error %q, name %q", blank, errorOf(rec), name())
		}
	}
	if n := e.count(`SELECT count(*) FROM mock_servers WHERE id::text=$1 AND enabled`, out.ID); n != 1 {
		t.Errorf("a refused change changed enabled")
	}
	want(t, e.call(owner, "PATCH", "/api/mocks/"+out.ID, map[string]any{"name": "  Payments mock  "}), http.StatusNoContent)
	if name() != "Payments mock" {
		t.Errorf("name = %q, want it trimmed", name())
	}
	want(t, e.call(owner, "PATCH", "/api/mocks/"+out.ID, map[string]any{"enabled": false}), http.StatusNoContent)
	if name() != "Payments mock" {
		t.Errorf("a name left out changed to %q", name())
	}
}
