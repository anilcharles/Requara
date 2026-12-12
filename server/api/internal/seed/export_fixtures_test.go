package seed_test

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/api"
	"github.com/anilcharles/requara/server/api/internal/seed"
	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/jackc/pgx/v5/pgxpool"
)

// -update rewrites the fixtures the Rust seed port is checked against
// (server/api/rust/fixtures/seed). Without it the test compares the Go output
// with the committed fixtures, so the two can't drift apart silently.
var updateFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/seed from the Go seed output")

const (
	fixtureDir       = "../../rust/fixtures/seed"
	fixturePublicURL = "http://requara.test"
)

// The owners are mixed case on purpose: Invite stores them lower-cased.
var fixtureOwners = []string{"Admin@Example.com", "ops@example.com"}

// fixtureDrop removes what differs between runs (generated ids, timestamps) and
// turns the stored spec documents into JSON values.
func fixtureDrop(m map[string]any) map[string]any {
	for k := range m {
		if k == "id" || k == "workspace_id" || k == "api_id" || k == "env_id" || strings.HasSuffix(k, "_at") {
			delete(m, k)
		}
	}
	for _, k := range []string{"draft_spec", "spec"} {
		if s, ok := m[k].(string); ok {
			var v any
			if err := json.Unmarshal([]byte(s), &v); err == nil {
				m[k] = v
			}
		}
	}
	return m
}

func fixtureRows(t *testing.T, pool *pgxpool.Pool, query string) []map[string]any {
	t.Helper()
	rows, err := pool.Query(context.Background(), query)
	if err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	defer rows.Close()
	out := []map[string]any{}
	for rows.Next() {
		var raw []byte
		if err := rows.Scan(&raw); err != nil {
			t.Fatal(err)
		}
		var m map[string]any
		if err := json.Unmarshal(raw, &m); err != nil {
			t.Fatal(err)
		}
		out = append(out, fixtureDrop(m))
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return out
}

func TestExportFixtures(t *testing.T) {
	// The Rust crate embeds its own copy of the spec (the release image's Rust
	// stage cannot see internal/); the two must stay identical.
	goSpec, err := os.ReadFile("specs/shipments.yaml")
	if err != nil {
		t.Fatal(err)
	}
	copied, err := os.ReadFile("../../rust/fixtures/seed/shipments.yaml")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(goSpec, copied) {
		t.Fatal("rust/fixtures/seed/shipments.yaml differs from internal/seed/specs/shipments.yaml; copy the file over")
	}
	pool := testdb.Migrated(t)
	b, _ := baoClient(t)
	ctx := context.Background()
	if err := seed.Run(ctx, pool, b, fixturePublicURL, fixtureOwners, api.SyncRequests); err != nil {
		t.Fatalf("Run: %v", err)
	}
	if err := seed.Invite(ctx, pool, []string{"Dana@Fieldline.example"}); err != nil {
		t.Fatalf("Invite: %v", err)
	}
	demo := map[string]any{
		"workspaces":   fixtureRows(t, pool, `SELECT to_jsonb(w) FROM workspaces w ORDER BY w.slug`),
		"invites":      fixtureRows(t, pool, `SELECT to_jsonb(i) || jsonb_build_object('workspace', w.slug) FROM invites i JOIN workspaces w ON w.id = i.workspace_id ORDER BY i.email`),
		"apis":         fixtureRows(t, pool, `SELECT to_jsonb(a) FROM apis a ORDER BY a.slug`),
		"api_versions": fixtureRows(t, pool, `SELECT to_jsonb(v) || jsonb_build_object('api', a.slug) FROM api_versions v JOIN apis a ON a.id = v.api_id ORDER BY a.slug, v.version`),
		"requests":     fixtureRows(t, pool, `SELECT to_jsonb(r) || jsonb_build_object('api', a.slug) FROM requests r JOIN apis a ON a.id = r.api_id ORDER BY a.slug, r.operation_key`),
		"mock_servers": fixtureRows(t, pool, `SELECT to_jsonb(m) || jsonb_build_object('api', a.slug) FROM mock_servers m LEFT JOIN apis a ON a.id = m.api_id ORDER BY m.slug`),
		"environments": fixtureRows(t, pool, `SELECT to_jsonb(e) FROM environments e ORDER BY e.sort`),
		"env_vars":     fixtureRows(t, pool, `SELECT to_jsonb(v) || jsonb_build_object('env', e.name) FROM env_vars v JOIN environments e ON e.id = v.env_id ORDER BY e.sort, v.sort`),
	}
	demoJSON := marshalFixture(t, demo)
	input := marshalFixture(t, map[string]any{"public_url": fixturePublicURL, "owners": fixtureOwners, "dana": "Dana@Fieldline.example"})

	if *updateFixtures {
		if err := os.MkdirAll(fixtureDir, 0o755); err != nil {
			t.Fatal(err)
		}
		writeFixture(t, filepath.Join(fixtureDir, "input.json"), input)
		writeFixture(t, filepath.Join(fixtureDir, "demo.json"), demoJSON)
		return
	}
	for name, want := range map[string][]byte{"input.json": input, "demo.json": demoJSON} {
		got, err := os.ReadFile(filepath.Join(fixtureDir, name))
		if err != nil {
			t.Fatalf("%s: %v (run go test -run TestExportFixtures -update)", name, err)
		}
		if !bytes.Equal(got, want) {
			t.Errorf("%s differs from the Go seed output; run go test -run TestExportFixtures -update", name)
		}
	}
}

func marshalFixture(t *testing.T, v any) []byte {
	t.Helper()
	out, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	return append(out, '\n')
}

func writeFixture(t *testing.T, path string, data []byte) {
	t.Helper()
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatal(err)
	}
}
