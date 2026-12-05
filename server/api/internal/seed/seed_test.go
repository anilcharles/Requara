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
	if err := seed.Run(ctx, pool, b, "http://requara.test", api.SyncRequests); err != nil {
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
	// Payments has unpublished changes.
	var current, draft string
	if err := pool.QueryRow(ctx, `SELECT current_version, draft_version FROM apis WHERE slug = 'payments-api'`).Scan(&current, &draft); err != nil ||
		current != "v2.4.0" || draft != "v2.5.0" {
		t.Errorf("payments versions: current %q draft %q err %v", current, draft, err)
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
	if seen["base_url"].Value != "http://requara.test/mock/payments-sandbox" {
		t.Errorf("base_url = %q, want the public URL's mock server", seen["base_url"].Value)
	}
}

func TestRunTwiceDoesNotDuplicate(t *testing.T) {
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if err := seed.Run(ctx, pool, b, "http://requara.test", api.SyncRequests); err != nil {
		t.Fatalf("first Run: %v", err)
	}
	first := counts(t, pool)
	// What someone changed after the first start is left alone.
	if _, err := pool.Exec(ctx, `UPDATE workspaces SET name = 'Renamed' WHERE slug = 'acme-payments'`); err != nil {
		t.Fatal(err)
	}
	if err := seed.Run(ctx, pool, b, "http://requara.test", api.SyncRequests); err != nil {
		t.Fatalf("second Run: %v", err)
	}
	second := counts(t, pool)
	for _, table := range counted {
		if first[table] != second[table] {
			t.Errorf("%s: %d rows after the first run, %d after the second", table, first[table], second[table])
		}
	}
	var name string
	if err := pool.QueryRow(ctx, `SELECT name FROM workspaces WHERE slug = 'acme-payments'`).Scan(&name); err != nil || name != "Renamed" {
		t.Errorf("workspace name = %q (err %v), want it left as renamed", name, err)
	}
}

func TestRunRollsBackWhenASecretCannotBeEncrypted(t *testing.T) {
	pool := testdb.Migrated(t)
	b, fake := baoClient(t)
	fake.Fail("transit/", http.StatusForbidden)
	if err := seed.Run(context.Background(), pool, b, "http://requara.test", api.SyncRequests); err == nil {
		t.Fatal("Run should fail when OpenBao refuses to encrypt")
	}
	for table, n := range counts(t, pool) {
		if n != 0 {
			t.Errorf("%s: %d rows left after a failed seed, want 0 (one transaction)", table, n)
		}
	}
	// Once OpenBao answers again, the next start seeds everything.
	fake.Fail("transit/", 0)
	if err := seed.Run(context.Background(), pool, b, "http://requara.test", api.SyncRequests); err != nil {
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
	err := seed.Run(context.Background(), pool, b, "http://requara.test",
		func(context.Context, pgx.Tx, string, string, *openapi3.T, string) error { return boom })
	if !errors.Is(err, boom) {
		t.Fatalf("err = %v, want the syncer's error", err)
	}
	if n := counts(t, pool)["workspaces"]; n != 0 {
		t.Errorf("workspaces: %d rows left, want 0", n)
	}
}
