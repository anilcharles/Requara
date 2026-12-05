package api

import (
	"net/http"
	"strings"
	"testing"
)

type workspaceRow struct{ ID, Name, Role string }

func TestNewWorkspace(t *testing.T) {
	w := newWorld(t)
	var made workspaceRow
	decode(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": "  Nomad's place "}), http.StatusCreated, &made)
	if made.ID == "" || made.Name != "Nomad's place" || made.Role != "owner" {
		t.Fatalf("created %+v", made)
	}
	var list []workspaceRow
	decode(t, w.call(w.nomad, "GET", "/api/workspaces", nil), http.StatusOK, &list)
	same(t, "nomad's workspaces", list, []workspaceRow{made})
	// Now they have somewhere to work.
	want(t, w.call(w.nomad, "POST", "/api/requests", map[string]any{"name": "first"}), http.StatusCreated)
	if n := w.count(`SELECT count(*) FROM audit_events WHERE action = 'workspace.created' AND target_id = $1 AND actor_id = 'nomad'`, made.ID); n != 1 {
		t.Errorf("%d audit events for the new workspace, want 1", n)
	}

	// The same name again gets its own slug.
	var second workspaceRow
	decode(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": "Nomad's place"}), http.StatusCreated, &second)
	if n := w.count(`SELECT count(DISTINCT slug) FROM workspaces WHERE name = 'Nomad''s place'`); n != 2 {
		t.Errorf("%d distinct slugs for two workspaces of one name", n)
	}

	want(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": "  "}), http.StatusBadRequest)
	want(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": strings.Repeat("n", 81)}), http.StatusBadRequest)
	want(t, w.call("", "POST", "/api/workspaces", map[string]any{"name": "x"}), http.StatusUnauthorized)
}

func TestNewWorkspaceWhenAnAdminTurnedItOff(t *testing.T) {
	w := newWorld(t)
	w.exec(`INSERT INTO instance_settings (key, value) VALUES ('settings', '{"allowWorkspaceCreation": false}')`)
	want(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": "Mine"}), http.StatusForbidden)
	w.exec(`UPDATE users SET is_admin = true WHERE id = 'nomad'`)
	want(t, w.call(w.nomad, "POST", "/api/workspaces", map[string]any{"name": "Mine"}), http.StatusCreated)
}

func TestListWorkspacesShowsOnlyTheCallersOwn(t *testing.T) {
	w := newWorld(t)
	var list []workspaceRow
	decode(t, w.call(w.victor, "GET", "/api/workspaces", nil), http.StatusOK, &list)
	same(t, "victor's workspaces", list, []workspaceRow{{ID: w.acme, Name: "Acme", Role: "viewer"}})
	decode(t, w.call(w.mallory, "GET", "/api/workspaces", nil), http.StatusOK, &list)
	same(t, "mallory's workspaces", list, []workspaceRow{{ID: w.other, Name: "Other", Role: "owner"}})
}

func TestListMembers(t *testing.T) {
	w := newWorld(t)
	type member struct {
		UserID, Role string
		Pending      bool
	}
	var list []member
	decode(t, w.call(w.victor, "GET", "/api/members", nil), http.StatusOK, &list)
	same(t, "Acme's members", list, []member{{"edith", "editor", false}, {"olivia", "owner", false}, {"victor", "viewer", false}})
	decode(t, w.call(w.mallory, "GET", "/api/members", nil), http.StatusOK, &list)
	same(t, "what mallory sees", list, []member{{"mallory", "owner", false}})
	// Asking for Acme by name is refused.
	want(t, w.call(w.mallory, "GET", "/api/members", nil, "X-Workspace: "+w.acme), http.StatusForbidden)
}

func role(w *world, ws, user string) string {
	w.t.Helper()
	var r string
	if err := w.db.QueryRow(w.t.Context(), `SELECT role FROM members WHERE workspace_id::text = $1 AND user_id = $2`, ws, user).Scan(&r); err != nil {
		return ""
	}
	return r
}

func TestSetMember(t *testing.T) {
	w := newWorld(t)
	// Only owners change roles.
	for who, token := range map[string]string{"editor": w.edith, "viewer": w.victor} {
		if rec := w.call(token, "PATCH", "/api/members/victor", map[string]any{"role": "owner"}); rec.Code != http.StatusForbidden {
			t.Errorf("%s changing a role → %d, want 403", who, rec.Code)
		}
	}
	// An owner of another workspace can't reach into this one.
	want(t, w.call(w.mallory, "PATCH", "/api/members/victor", map[string]any{"role": "owner"}), http.StatusNotFound)
	want(t, w.call(w.mallory, "PATCH", "/api/members/victor", map[string]any{"role": "owner"}, "X-Workspace: "+w.acme), http.StatusForbidden)
	if got := role(w, w.acme, "victor"); got != "viewer" {
		t.Fatalf("victor is now %q in Acme", got)
	}
	if got := role(w, w.other, "victor"); got != "" {
		t.Fatalf("victor was added to Other as %q", got)
	}

	want(t, w.call(w.olivia, "PATCH", "/api/members/victor", map[string]any{"role": "editor"}), http.StatusNoContent)
	if got := role(w, w.acme, "victor"); got != "editor" {
		t.Errorf("victor is %q, want editor", got)
	}
	// The new role counts at once.
	want(t, w.call(w.victor, "POST", "/api/requests", map[string]any{"name": "now allowed"}), http.StatusCreated)

	want(t, w.call(w.olivia, "PATCH", "/api/members/victor", map[string]any{"role": "admin"}), http.StatusBadRequest)
	want(t, w.call(w.olivia, "PATCH", "/api/members/mallory", map[string]any{"role": "viewer"}), http.StatusNotFound)
	// The last owner can't demote themselves.
	rec := w.call(w.olivia, "PATCH", "/api/members/olivia", map[string]any{"role": "viewer"})
	want(t, rec, http.StatusBadRequest)
	if errorOf(rec) != errLastOwner.Error() {
		t.Errorf("error = %q", errorOf(rec))
	}
	// With a second owner, they can.
	want(t, w.call(w.olivia, "PATCH", "/api/members/edith", map[string]any{"role": "owner"}), http.StatusNoContent)
	want(t, w.call(w.olivia, "PATCH", "/api/members/olivia", map[string]any{"role": "viewer"}), http.StatusNoContent)
	if got := role(w, w.acme, "olivia"); got != "viewer" {
		t.Errorf("olivia is %q, want viewer", got)
	}
}

func TestRemoveMember(t *testing.T) {
	w := newWorld(t)
	// Not an owner: can't remove someone else.
	want(t, w.call(w.edith, "DELETE", "/api/members/victor", nil), http.StatusForbidden)
	// An owner elsewhere: nobody of that name in their workspace.
	want(t, w.call(w.mallory, "DELETE", "/api/members/victor", nil), http.StatusNotFound)
	want(t, w.call(w.mallory, "DELETE", "/api/members/victor", nil, "X-Workspace: "+w.acme), http.StatusForbidden)
	if role(w, w.acme, "victor") != "viewer" {
		t.Fatal("victor was removed by someone who may not")
	}
	// The last owner can't leave.
	want(t, w.call(w.olivia, "DELETE", "/api/members/olivia", nil), http.StatusBadRequest)

	want(t, w.call(w.olivia, "DELETE", "/api/members/victor", nil), http.StatusNoContent)
	if role(w, w.acme, "victor") != "" {
		t.Error("victor is still a member")
	}
	want(t, w.call(w.victor, "GET", "/api/collections", nil), http.StatusForbidden) // no workspace left
	want(t, w.call(w.olivia, "DELETE", "/api/members/victor", nil), http.StatusNotFound)

	// Anyone may leave.
	want(t, w.call(w.edith, "DELETE", "/api/members/edith", nil), http.StatusNoContent)
	if role(w, w.acme, "edith") != "" {
		t.Error("edith is still a member after leaving")
	}
	for action, n := range map[string]int{"member.removed": 1, "member.left": 1} {
		if got := w.count(`SELECT count(*) FROM audit_events WHERE action = $1 AND workspace_id::text = $2`, action, w.acme); got != n {
			t.Errorf("%d %s audit events, want %d", got, action, n)
		}
	}
}

func TestRevokeInvite(t *testing.T) {
	w := newWorld(t)
	w.exec(`INSERT INTO invites (workspace_id, email, role, invited_by) VALUES ($1, 'New.Person@example.test', 'editor', 'olivia')`, w.acme)
	const path = "/api/members/invite?email=new.person@EXAMPLE.test"

	want(t, w.call(w.edith, "DELETE", path, nil), http.StatusForbidden)
	want(t, w.call(w.mallory, "DELETE", path, nil), http.StatusNotFound)
	want(t, w.call(w.mallory, "DELETE", path, nil, "X-Workspace: "+w.acme), http.StatusForbidden)
	if n := w.count(`SELECT count(*) FROM invites`); n != 1 {
		t.Fatal("the invite was cancelled by someone who may not")
	}
	want(t, w.call(w.olivia, "DELETE", path, nil), http.StatusNoContent)
	want(t, w.call(w.olivia, "DELETE", path, nil), http.StatusNotFound)
}
