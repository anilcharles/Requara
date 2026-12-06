package db_test

import (
	"context"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// olderDatabase returns the URL of a test database migrated only up to
// version, with one row in it, and no open connections.
func olderDatabase(t *testing.T, version int64) string {
	t.Helper()
	pool := testdb.New(t)
	dbURL := pool.Config().ConnString()
	if version > 0 {
		if err := db.MigrateTo(context.Background(), pool, version); err != nil {
			t.Fatal(err)
		}
		if _, err := pool.Exec(context.Background(), `INSERT INTO workspaces (name, slug) VALUES ('Kept', 'kept')`); err != nil {
			t.Fatal(err)
		}
	}
	pool.Close()
	return dbURL
}

func dropLater(t *testing.T, dbURL, name string) {
	t.Cleanup(func() {
		u, _ := url.Parse(dbURL)
		u.Path = "/postgres"
		c, err := pgx.Connect(context.Background(), u.String())
		if err != nil {
			t.Error(err)
			return
		}
		defer c.Close(context.Background())
		if _, err := c.Exec(context.Background(), `DROP DATABASE IF EXISTS `+pgx.Identifier{name}.Sanitize()+` WITH (FORCE)`); err != nil {
			t.Errorf("drop backup %s: %v", name, err)
		}
	})
}

func version(t *testing.T, dbURL string) (int64, bool) {
	t.Helper()
	c, err := pgx.Connect(context.Background(), dbURL)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close(context.Background())
	v, ok, err := db.SchemaVersion(context.Background(), c)
	if err != nil {
		t.Fatal(err)
	}
	return v, ok
}

func TestOlderSchemaIsBackedUpBeforeMigrating(t *testing.T) {
	ctx := context.Background()
	latest, err := db.LatestVersion()
	if err != nil || latest < 2 {
		t.Fatalf("LatestVersion = %d, %v", latest, err)
	}
	dbURL := olderDatabase(t, latest-1)
	now := time.Date(2026, 12, 6, 10, 0, 0, 0, time.UTC)

	name, err := db.BackupIfOlder(ctx, dbURL, now)
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	if name == "" {
		t.Fatal("an older schema should be backed up")
	}
	dropLater(t, dbURL, name)
	if !strings.Contains(name, "_backup_v") || !strings.HasSuffix(name, "20261206100000") {
		t.Errorf("backup name = %q", name)
	}

	// The backup holds the old schema and the data.
	u, _ := url.Parse(dbURL)
	u.Path = "/" + name
	if v, _ := version(t, u.String()); v != latest-1 {
		t.Errorf("backup schema version = %d, want %d", v, latest-1)
	}
	c, err := pgx.Connect(ctx, u.String())
	if err != nil {
		t.Fatal(err)
	}
	var n int
	if err := c.QueryRow(ctx, `SELECT count(*) FROM workspaces WHERE slug = 'kept'`).Scan(&n); err != nil || n != 1 {
		t.Errorf("backup lost the data: n=%d err=%v", n, err)
	}
	_ = c.Close(ctx)

	// Up to date now: a second start takes no backup.
	pool, err := db.Start(ctx, dbURL)
	if err != nil {
		t.Fatalf("Start: %v", err)
	}
	pool.Close()
	if v, _ := version(t, dbURL); v != latest {
		t.Errorf("version after Start = %d, want %d", v, latest)
	}
	if again, err := db.BackupIfOlder(ctx, dbURL, now.Add(time.Hour)); err != nil || again != "" {
		t.Errorf("an up-to-date schema took a backup: %q, %v", again, err)
	}
}

func TestFreshDatabaseTakesNoBackup(t *testing.T) {
	dbURL := olderDatabase(t, 0)
	name, err := db.BackupIfOlder(context.Background(), dbURL, time.Now())
	if err != nil || name != "" {
		t.Fatalf("fresh database: backup %q, err %v; want none", name, err)
	}
}

func TestFailedBackupStopsMigration(t *testing.T) {
	ctx := context.Background()
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	// Another session on the database: Postgres refuses to copy it.
	other, err := pgxpool.New(ctx, dbURL)
	if err != nil {
		t.Fatal(err)
	}
	if err := other.Ping(ctx); err != nil {
		t.Fatal(err)
	}
	pool, err := db.Start(ctx, dbURL)
	if err == nil {
		pool.Close()
		t.Fatal("Start should fail when the backup fails")
	}
	other.Close()
	if !strings.Contains(err.Error(), "not migrating") {
		t.Errorf("error = %v", err)
	}
	if v, _ := version(t, dbURL); v != latest-1 {
		t.Errorf("schema was migrated to %d after a failed backup, want %d", v, latest-1)
	}
}

func TestBackupNameFitsPostgres(t *testing.T) {
	name := db.BackupName(strings.Repeat("a", 80), 4, time.Now())
	if len(name) > 63 || !strings.Contains(name, "_backup_v4_") {
		t.Errorf("backupName = %q (%d)", name, len(name))
	}
}
