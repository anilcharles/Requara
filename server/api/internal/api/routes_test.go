package api

import (
	"strings"
	"testing"
)

// The route list must cover the API the clients call. The checks here are
// about the list itself; the parity run compares the answers.
func TestRouteListCoversTheAPI(t *testing.T) {
	routes, err := RouteList()
	if err != nil {
		t.Fatal(err)
	}
	seen := map[string]bool{}
	for _, r := range routes {
		key := r.Method + " " + r.Path
		if seen[key] {
			t.Errorf("route %s listed twice", key)
		}
		seen[key] = true
		if !strings.HasPrefix(r.Path, "/") {
			t.Errorf("route %s: path does not start with /", key)
		}
		if r.Handler == "" || r.Handler == "unknown" {
			t.Errorf("route %s: no handler name", key)
		}
	}
	for _, want := range []string{"GET /healthz", "GET /api/me", "PATCH /api/me/preferences", "GET /auth/callback", "GET /api/admin/audit"} {
		if !seen[want] {
			t.Errorf("route %s missing from the list", want)
		}
	}
	if len(routes) < 100 {
		t.Errorf("only %d routes; the API has about 126", len(routes))
	}
}
