package api

import (
	"context"
	"net/http"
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
