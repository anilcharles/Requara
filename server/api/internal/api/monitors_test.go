package api

import (
	"context"
	"net/http"
	"strings"
	"testing"
)

// POST /api/monitors honours "enabled"; omitted means enabled. The scheduler
// runs only the enabled ones.
func TestMonitorCreateEnabled(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)

	create := func(body map[string]any) string {
		t.Helper()
		body["target"] = c.ID
		var m struct{ ID string }
		decode(t, e.call(owner, "POST", "/api/monitors", body), http.StatusCreated, &m)
		return m.ID
	}
	off := create(map[string]any{"name": "Off", "enabled": false})
	on := create(map[string]any{"name": "On", "enabled": true})
	omitted := create(map[string]any{"name": "Omitted"})

	var list []monitorOut
	decode(t, e.call(owner, "GET", "/api/monitors", nil), http.StatusOK, &list)
	got := map[string]bool{}
	for _, m := range list {
		got[m.ID] = m.Enabled
	}
	for id, wantEnabled := range map[string]bool{off: false, on: true, omitted: true} {
		if en, ok := got[id]; !ok || en != wantEnabled {
			t.Errorf("monitor %s: enabled = %v (listed %v), want %v", id, en, ok, wantEnabled)
		}
	}

	e.srv.RunDueMonitors(context.Background())
	for id, wantRuns := range map[string]int{off: 0, on: 1, omitted: 1} {
		if n := e.count(`SELECT count(*) FROM monitor_runs WHERE monitor_id::text=$1`, id); n != wantRuns {
			t.Errorf("monitor %s: %d runs, want %d", id, n, wantRuns)
		}
	}
}

// A monitor's target is scratch or a collection or API of the workspace; the
// list never names a target from another workspace.
func TestMonitorTargetStaysInWorkspace(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var other string
	if err := e.srv.db.QueryRow(context.Background(), `INSERT INTO workspaces (name, slug) VALUES ('Other', 'other') RETURNING id::text`).Scan(&other); err != nil {
		t.Fatal(err)
	}
	var foreign string
	if err := e.srv.db.QueryRow(context.Background(), `INSERT INTO collections (workspace_id, name) VALUES ($1, 'Foreign') RETURNING id::text`, other).Scan(&foreign); err != nil {
		t.Fatal(err)
	}
	rec := e.call(owner, "POST", "/api/monitors", map[string]any{"target": foreign})
	if rec.Code != http.StatusBadRequest || !strings.Contains(rec.Body.String(), "Target not found") {
		t.Fatalf("foreign target: status %d body %s, want 400 Target not found", rec.Code, rec.Body.String())
	}
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "Mine"}), http.StatusCreated, &c)
	decode(t, e.call(owner, "POST", "/api/monitors", map[string]any{"target": c.ID}), http.StatusCreated, &struct{ ID string }{})
	decode(t, e.call(owner, "POST", "/api/monitors", map[string]any{"target": "scratch"}), http.StatusCreated, &struct{ ID string }{})
	// a stray row with a foreign target
	if _, err := e.srv.db.Exec(context.Background(), `INSERT INTO monitors (workspace_id, name, target) SELECT workspace_id, 'Stray', $1 FROM monitors LIMIT 1`, foreign); err != nil {
		t.Fatal(err)
	}
	var list []monitorOut
	decode(t, e.call(owner, "GET", "/api/monitors", nil), http.StatusOK, &list)
	names := map[string]string{}
	for _, m := range list {
		names[m.Name] = m.TargetName
	}
	if names["Stray"] != "Scratch" || names["Monitor"] == "Foreign" {
		t.Errorf("target names = %v, want the stray row listed as Scratch", names)
	}
}
