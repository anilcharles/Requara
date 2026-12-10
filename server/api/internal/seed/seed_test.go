package seed_test

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/api"
	"github.com/anilcharles/requara/server/api/internal/bao"
	"github.com/anilcharles/requara/server/api/internal/seed"
	"github.com/anilcharles/requara/server/api/internal/testbao"
	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/getkin/kin-openapi/openapi3"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

var counted = []string{"workspaces", "apis", "api_versions", "requests", "mock_servers", "environments", "env_vars"}

func counts(t *testing.T, pool *pgxpool.Pool) map[string]int {
	t.Helper()
	out := map[string]int{}
	for _, table := range counted {
		var n int
		if err := pool.QueryRow(context.Background(), `SELECT count(*) FROM `+table).Scan(&n); err != nil {
			t.Fatal(err)
		}
		out[table] = n
	}
	return out
}

func baoClient(t *testing.T) (*bao.Client, *testbao.Fake) {
	t.Helper()
	fake := testbao.New(t)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	b, err := bao.New(ctx, fake.URL, testbao.RoleID, testbao.SecretID)
	if err != nil {
		t.Fatal(err)
	}
	return b, fake
}

func TestRunSeedsAnEmptyDatabase(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if err := seed.Run(ctx, pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("Run: %v", err)
	}
	got := counts(t, pool)
	for table, want := range map[string]int{"workspaces": 1, "apis": 6, "api_versions": 5, "mock_servers": 3, "environments": 4, "env_vars": 19} {
		if got[table] != want {
			t.Errorf("%s: %d rows, want %d", table, got[table], want)
		}
	}
	if got["requests"] < 15 {
		t.Errorf("requests: %d rows, want one per operation of six APIs", got["requests"])
	}

	// Every API has its saved requests.
	var without int
	if err := pool.QueryRow(ctx, `SELECT count(*) FROM apis a WHERE NOT EXISTS (SELECT 1 FROM requests r WHERE r.api_id = a.id)`).Scan(&without); err != nil || without != 0 {
		t.Errorf("%d APIs have no requests (err %v)", without, err)
	}
	// The demo workspace, with auto-join off: nobody joins it unless an
	// admin turns that on.
	var name string
	var autoJoin bool
	if err := pool.QueryRow(ctx, `SELECT name, auto_join FROM workspaces WHERE slug = $1`, seed.Slug).Scan(&name, &autoJoin); err != nil ||
		name != "Fieldline Logistics" || autoJoin {
		t.Errorf("workspace %q auto_join %v err %v, want Fieldline Logistics with auto-join off", name, autoJoin, err)
	}
	// The Shipments API has unpublished changes.
	var current, draft string
	if err := pool.QueryRow(ctx, `SELECT current_version, draft_version FROM apis WHERE slug = 'shipments-api'`).Scan(&current, &draft); err != nil ||
		current != "v2.4.0" || draft != "v2.5.0" {
		t.Errorf("shipments versions: current %q draft %q err %v", current, draft, err)
	}
	// The saved "Create a shipment" request is filled in.
	var body string
	if err := pool.QueryRow(ctx, `SELECT r.body FROM requests r JOIN apis a ON a.id = r.api_id
		WHERE a.slug = 'shipments-api' AND r.operation_key = 'POST /v2/shipments'`).Scan(&body); err != nil || !strings.Contains(body, "{{location_id}}") {
		t.Errorf("create-shipment body %q err %v", body, err)
	}
	// Secrets are stored as ciphertext only; plain values keep their value.
	rows, err := pool.Query(ctx, `SELECT v.key, v.value, v.ciphertext, v.kind FROM env_vars v JOIN environments e ON e.id = v.env_id WHERE e.name = 'Production'`)
	if err != nil {
		t.Fatal(err)
	}
	type variable struct{ Key, Value, Ciphertext, Kind string }
	vars, err := pgx.CollectRows(rows, pgx.RowToStructByPos[variable])
	if err != nil {
		t.Fatal(err)
	}
	seen := map[string]variable{}
	for _, v := range vars {
		seen[v.Key] = v
		if v.Kind == "secret" && (v.Value != "" || !strings.HasPrefix(v.Ciphertext, "vault:v1:")) {
			t.Errorf("secret %s: value %q ciphertext %q", v.Key, v.Value, v.Ciphertext)
		}
		if v.Kind != "secret" && v.Ciphertext != "" {
			t.Errorf("%s is not a secret but has ciphertext", v.Key)
		}
	}
	if seen["secret_key"].Ciphertext != testbao.Seal("demo-live-secret-not-a-real-key") {
		t.Errorf("secret_key ciphertext = %q", seen["secret_key"].Ciphertext)
	}
	if seen["base_url"].Value != "http://requara.test/mock/shipments-sandbox" {
		t.Errorf("base_url = %q, want the public URL's mock server", seen["base_url"].Value)
	}
}

func TestRunTwiceDoesNotDuplicate(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if err := seed.Run(ctx, pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("first Run: %v", err)
	}
	first := counts(t, pool)
	// What someone changed after the first start is left alone.
	if _, err := pool.Exec(ctx, `UPDATE workspaces SET name = 'Renamed' WHERE slug = $1`, seed.Slug); err != nil {
		t.Fatal(err)
	}
	if err := seed.Run(ctx, pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("second Run: %v", err)
	}
	second := counts(t, pool)
	for _, table := range counted {
		if first[table] != second[table] {
			t.Errorf("%s: %d rows after the first run, %d after the second", table, first[table], second[table])
		}
	}
	var name string
	if err := pool.QueryRow(ctx, `SELECT name FROM workspaces WHERE slug = $1`, seed.Slug).Scan(&name); err != nil || name != "Renamed" {
		t.Errorf("workspace name = %q (err %v), want it left as renamed", name, err)
	}
}

// The instance admins are invited as owners; nobody else is.
func TestRunInvitesTheAdminsAsOwners(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if err := seed.Run(ctx, pool, b, "http://requara.test", []string{"Admin@Example.com", "ops@example.com"}, api.SyncRequests); err != nil {
		t.Fatalf("Run: %v", err)
	}
	rows, err := pool.Query(ctx, `SELECT i.email || ':' || i.role FROM invites i JOIN workspaces w ON w.id = i.workspace_id WHERE w.slug = $1 ORDER BY 1`, seed.Slug)
	if err != nil {
		t.Fatal(err)
	}
	got, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		t.Fatal(err)
	}
	if strings.Join(got, ",") != "admin@example.com:owner,ops@example.com:owner" {
		t.Errorf("invites: %v", got)
	}
}

// A database that has the demo from before the rename keeps it as it is
// and gets no second demo.
func TestRunLeavesTheOldDemoAlone(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if _, err := pool.Exec(ctx, `INSERT INTO workspaces (name, slug, auto_join) VALUES ('Acme Payments', 'acme-payments', true)`); err != nil {
		t.Fatal(err)
	}
	if err := seed.Run(ctx, pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("Run: %v", err)
	}
	if got := counts(t, pool); got["workspaces"] != 1 || got["apis"] != 0 {
		t.Errorf("after Run: %v, want the old workspace only", got)
	}
}

func TestRunRollsBackWhenASecretCannotBeEncrypted(t *testing.T) {
	pool := testdb.Migrated(t)
	b, fake := baoClient(t)
	fake.Fail("transit/", http.StatusForbidden)
	if err := seed.Run(context.Background(), pool, b, "http://requara.test", nil, api.SyncRequests); err == nil {
		t.Fatal("Run should fail when OpenBao refuses to encrypt")
	}
	for table, n := range counts(t, pool) {
		if n != 0 {
			t.Errorf("%s: %d rows left after a failed seed, want 0 (one transaction)", table, n)
		}
	}
	// Once OpenBao answers again, the next start seeds everything.
	fake.Fail("transit/", 0)
	if err := seed.Run(context.Background(), pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("Run after the failure cleared: %v", err)
	}
	if n := counts(t, pool)["apis"]; n != 6 {
		t.Errorf("apis: %d rows, want 6", n)
	}
}

func TestRunRollsBackWhenSyncFails(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	boom := errors.New("sync failed")
	err := seed.Run(context.Background(), pool, b, "http://requara.test", nil,
		func(context.Context, pgx.Tx, string, string, *openapi3.T, string) error { return boom })
	if !errors.Is(err, boom) {
		t.Fatalf("err = %v, want the syncer's error", err)
	}
	if n := counts(t, pool)["workspaces"]; n != 0 {
		t.Errorf("workspaces: %d rows left, want 0", n)
	}
}

// Invite adds people to the demo in a database seeded before they were
// listed, once, and leaves out who is a member already.
func TestInviteAddsPeopleToTheDemo(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	invites := func() string {
		t.Helper()
		rows, err := pool.Query(ctx, `SELECT i.email || ':' || i.role FROM invites i JOIN workspaces w ON w.id = i.workspace_id WHERE w.slug = $1 ORDER BY 1`, seed.Slug)
		if err != nil {
			t.Fatal(err)
		}
		got, err := pgx.CollectRows(rows, pgx.RowTo[string])
		if err != nil {
			t.Fatal(err)
		}
		return strings.Join(got, ",")
	}

	// No demo yet: nothing to invite to.
	if err := seed.Invite(ctx, pool, []string{"dana@fieldline.example"}); err != nil {
		t.Fatalf("Invite before the demo: %v", err)
	}
	if err := seed.Run(ctx, pool, b, "http://requara.test", nil, api.SyncRequests); err != nil {
		t.Fatalf("Run: %v", err)
	}
	if got := invites(); got != "" {
		t.Errorf("invites after Run with no admins: %q", got)
	}

	// Sam is a member already; Dana is invited once, however often it runs.
	if _, err := pool.Exec(ctx, `INSERT INTO users (id, username, email, name) VALUES ('sam', 'sam', 'sam@fieldline.example', 'Sam')`); err != nil {
		t.Fatal(err)
	}
	if _, err := pool.Exec(ctx, `INSERT INTO members (workspace_id, user_id, role) SELECT id, 'sam', 'editor' FROM workspaces WHERE slug = $1`, seed.Slug); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := seed.Invite(ctx, pool, []string{"Dana@Fieldline.example", "SAM@fieldline.example"}); err != nil {
			t.Fatalf("Invite: %v", err)
		}
	}
	if got := invites(); got != "dana@fieldline.example:owner" {
		t.Errorf("invites: %q, want only dana as owner", got)
	}
	if err := seed.Invite(ctx, pool, nil); err != nil {
		t.Errorf("Invite with nobody: %v", err)
	}
}
