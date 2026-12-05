package db_test

import (
	"context"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

func tables(t *testing.T, pool *pgxpool.Pool) []string {
	t.Helper()
	rows, err := pool.Query(context.Background(), `SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' ORDER BY 1`)
	if err != nil {
		t.Fatal(err)
	}
	out, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func gooseVersion(t *testing.T, pool *pgxpool.Pool) (version int64, rows int) {
	t.Helper()
	if err := pool.QueryRow(context.Background(), `SELECT max(version_id), count(*) FROM goose_db_version`).Scan(&version, &rows); err != nil {
		t.Fatal(err)
	}
	return
}

func TestMigrateEmptyDatabase(t *testing.T) {
	pool := testdb.New(t)
	ctx := context.Background()
	if got := tables(t, pool); len(got) != 0 {
		t.Fatalf("a new test database should be empty, has %v", got)
	}
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatalf("Migrate: %v", err)
	}
	have := map[string]bool{}
	for _, name := range tables(t, pool) {
		have[name] = true
	}
	// Requara's own tables, and River's queue.
	for _, want := range []string{"users", "sessions", "workspaces", "members", "apis", "requests", "collections",
		"environments", "env_vars", "history", "instance_settings", "river_job"} {
		if !have[want] {
			t.Errorf("table %s is missing after Migrate", want)
		}
	}
	if v, _ := gooseVersion(t, pool); v < 5 {
		t.Errorf("goose version = %d, want at least 5 (00005_collections.sql)", v)
	}
	// The schema takes the rows the server writes.
	var ws string
	if err := pool.QueryRow(ctx, `INSERT INTO workspaces (name, slug) VALUES ('W', 'w') RETURNING id::text`).Scan(&ws); err != nil {
		t.Fatalf("insert into the migrated schema: %v", err)
	}
}

func TestMigrateTwiceIsANoOp(t *testing.T) {
	pool := testdb.New(t)
	ctx := context.Background()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatalf("first Migrate: %v", err)
	}
	if _, err := pool.Exec(ctx, `INSERT INTO workspaces (name, slug) VALUES ('Kept', 'kept')`); err != nil {
		t.Fatal(err)
	}
	tablesBefore := tables(t, pool)
	versionBefore, rowsBefore := gooseVersion(t, pool)

	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatalf("second Migrate: %v", err)
	}
	version, rows := gooseVersion(t, pool)
	if version != versionBefore || rows != rowsBefore {
		t.Errorf("goose applied something again: version %d→%d, rows %d→%d", versionBefore, version, rowsBefore, rows)
	}
	if after := tables(t, pool); len(after) != len(tablesBefore) {
		t.Errorf("tables changed: %v → %v", tablesBefore, after)
	}
	var n int
	if err := pool.QueryRow(ctx, `SELECT count(*) FROM workspaces WHERE slug = 'kept'`).Scan(&n); err != nil || n != 1 {
		t.Errorf("data was not kept across the second Migrate: n=%d err=%v", n, err)
	}
}

func TestOpenFailsWhenPostgresIsNotThere(t *testing.T) {
	// Port 1 on this machine: nothing listens there. Needs no database.
	_, err := db.Open(context.Background(), "postgres://nobody:nothing@127.0.0.1:1/none?sslmode=disable&connect_timeout=2")
	if err == nil {
		t.Fatal("Open should fail when it can't reach Postgres")
	}
}

func TestOpenRejectsABadURL(t *testing.T) {
	if _, err := db.Open(context.Background(), "postgres://%zz"); err == nil {
		t.Fatal("Open should fail on a URL it can't parse")
	}
}
