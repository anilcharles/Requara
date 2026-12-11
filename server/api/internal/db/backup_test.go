package db_test

import (
	"context"
	"net/url"
	"os"
	"path/filepath"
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

	name, err := db.BackupIfOlder(ctx, dbURL, db.DatabaseBackup{}, now)
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	name = strings.TrimSuffix(strings.TrimPrefix(name, "postgres database "), " on the same server")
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
	pool, err := db.Start(ctx, dbURL, db.DatabaseBackup{})
	if err != nil {
		t.Fatalf("Start: %v", err)
	}
	pool.Close()
	if v, _ := version(t, dbURL); v != latest {
		t.Errorf("version after Start = %d, want %d", v, latest)
	}
	if again, err := db.BackupIfOlder(ctx, dbURL, db.DatabaseBackup{}, now.Add(time.Hour)); err != nil || again != "" {
		t.Errorf("an up-to-date schema took a backup: %q, %v", again, err)
	}
}

func TestFreshDatabaseTakesNoBackup(t *testing.T) {
	dbURL := olderDatabase(t, 0)
	name, err := db.BackupIfOlder(context.Background(), dbURL, db.DatabaseBackup{}, time.Now())
	if err != nil || name != "" {
		t.Fatalf("fresh database: backup %q, err %v; want none", name, err)
	}
}

// The version table can live outside public: goose puts it in the first
// schema on the user's search_path. The check must find it there too, or an
// older schema is migrated without a backup (#792).
func TestOlderSchemaOutsidePublicIsBackedUp(t *testing.T) {
	ctx := context.Background()
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	u, _ := url.Parse(dbURL)
	name := strings.TrimPrefix(u.Path, "/")
	c, err := pgx.Connect(ctx, dbURL)
	if err != nil {
		t.Fatal(err)
	}
	for _, q := range []string{
		`CREATE SCHEMA app`,
		`ALTER TABLE public.goose_db_version SET SCHEMA app`,
		`ALTER DATABASE ` + pgx.Identifier{name}.Sanitize() + ` SET search_path = app, public`,
	} {
		if _, err := c.Exec(ctx, q); err != nil {
			t.Fatalf("%s: %v", q, err)
		}
	}
	_ = c.Close(ctx)

	if v, ok := version(t, dbURL); !ok || v != latest-1 {
		t.Fatalf("SchemaVersion = %d, %v; want %d, true", v, ok, latest-1)
	}
	dir := filepath.Join(t.TempDir(), "backups")
	where, err := db.BackupIfOlder(ctx, dbURL, db.FileBackup{Dir: dir, PgDump: fakePgDump(t, false)}, time.Now())
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	if where == "" {
		t.Fatal("an older schema with its version table outside public should be backed up")
	}
	if _, err := os.Stat(where); err != nil {
		t.Errorf("backup file: %v", err)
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
	pool, err := db.Start(ctx, dbURL, db.DatabaseBackup{})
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

// fakePgDump writes a pg_dump stand-in that records its arguments and
// PGPASSWORD into the --file it is given, or fails.
func fakePgDump(t *testing.T, fail bool) string {
	t.Helper()
	script := "#!/bin/sh\nfor a; do case $a in --file=*) f=${a#--file=};; esac; done\n"
	if fail {
		script += "echo 'connection refused' >&2; exit 1\n"
	} else {
		script += "printf '%s\\n' \"$@\" \"pw=$PGPASSWORD\" > \"$f\"\n"
	}
	bin := filepath.Join(t.TempDir(), "pg_dump")
	if err := os.WriteFile(bin, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	return bin
}

func TestFileBackupDumpsIntoTheDirectory(t *testing.T) {
	ctx := context.Background()
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	dir := filepath.Join(t.TempDir(), "backups")
	b := db.FileBackup{Dir: dir, PgDump: fakePgDump(t, false)}

	where, err := db.BackupIfOlder(ctx, dbURL, b, time.Date(2026, 12, 6, 10, 0, 0, 0, time.UTC))
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	if filepath.Dir(where) != dir || !strings.HasSuffix(where, "_20261206100000.dump") {
		t.Fatalf("backup file = %q", where)
	}
	out, err := os.ReadFile(where)
	if err != nil {
		t.Fatal(err)
	}
	got := string(out)
	if !strings.Contains(got, "--format=custom") {
		t.Errorf("pg_dump args: %s", got)
	}
	u, _ := url.Parse(dbURL)
	if p, ok := u.User.Password(); ok && p != "" {
		if strings.Contains(got, ":"+p+"@") {
			t.Error("the password is on pg_dump's command line")
		}
		if !strings.Contains(got, "pw="+p) {
			t.Error("PGPASSWORD not passed to pg_dump")
		}
	}
	if left, _ := filepath.Glob(filepath.Join(dir, "*.partial")); len(left) != 0 {
		t.Errorf("partial files left: %v", left)
	}
}

func TestFailedFileBackupStopsMigration(t *testing.T) {
	ctx := context.Background()
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	dir := t.TempDir()
	pool, err := db.Start(ctx, dbURL, db.FileBackup{Dir: dir, PgDump: fakePgDump(t, true)})
	if err == nil {
		pool.Close()
		t.Fatal("Start should fail when pg_dump fails")
	}
	if !strings.Contains(err.Error(), "not migrating") || !strings.Contains(err.Error(), "connection refused") {
		t.Errorf("error = %v", err)
	}
	if v, _ := version(t, dbURL); v != latest-1 {
		t.Errorf("schema was migrated to %d after a failed backup", v)
	}
	if entries, _ := os.ReadDir(dir); len(entries) != 0 {
		t.Errorf("files left after a failed dump: %v", entries)
	}
}

func TestBackupOffMigratesWithoutBackup(t *testing.T) {
	b, err := db.NewBackup(db.BackupOff, "", 5, db.S3Settings{}, db.SFTPSettings{})
	if err != nil || b != nil {
		t.Fatalf("off: %v, %v", b, err)
	}
	if _, err := db.NewBackup("ftp", "/x", 5, db.S3Settings{}, db.SFTPSettings{}); err == nil {
		t.Error("an unknown method should be refused")
	}
	if _, err := db.NewBackup(db.BackupFile, "", 5, db.S3Settings{}, db.SFTPSettings{}); err == nil {
		t.Error("file without a directory should be refused")
	}
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	pool, err := db.Start(context.Background(), dbURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	pool.Close()
	if v, _ := version(t, dbURL); v != latest {
		t.Errorf("version = %d, want %d", v, latest)
	}
}

func TestUnwritableBackupDirStopsMigration(t *testing.T) {
	if os.Getuid() == 0 {
		t.Skip("root can write anywhere")
	}
	ctx := context.Background()
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	dir := t.TempDir()
	if err := os.Chmod(dir, 0o500); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.Chmod(dir, 0o700) })
	_, err := db.Start(ctx, dbURL, db.FileBackup{Dir: dir, PgDump: fakePgDump(t, false)})
	if err == nil || !strings.Contains(err.Error(), "not writable") {
		t.Fatalf("error = %v", err)
	}
	if v, _ := version(t, dbURL); v != latest-1 {
		t.Errorf("schema was migrated to %d", v)
	}
}

func TestFileBackupKeepsOnlyTheNewest(t *testing.T) {
	dir := t.TempDir()
	touch := func(name string) {
		if err := os.WriteFile(filepath.Join(dir, name), []byte("x"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	// Older backups of app (versions of different widths), plus files that
	// must survive: another database's backup and an unrelated file.
	touch("app_backup_v9_20260101000000.dump")
	touch("app_backup_v10_20260201000000.dump")
	touch("app_backup_v11_20260301000000.dump")
	touch("other_backup_v1_20250101000000.dump")
	touch("notes.txt")
	b := db.FileBackup{Dir: dir, PgDump: fakePgDump(t, false), Keep: 2}
	where, _, err := b.Save(context.Background(), "postgres://u@localhost/app", "app", "app_backup_v12_20260401000000")
	if err != nil {
		t.Fatal(err)
	}
	got, _ := filepath.Glob(filepath.Join(dir, "*"))
	for i := range got {
		got[i] = filepath.Base(got[i])
	}
	want := []string{"app_backup_v11_20260301000000.dump", "app_backup_v12_20260401000000.dump", "notes.txt", "other_backup_v1_20250101000000.dump"}
	if strings.Join(got, " ") != strings.Join(want, " ") {
		t.Errorf("left %v, want %v", got, want)
	}
	if filepath.Base(where) != "app_backup_v12_20260401000000.dump" {
		t.Errorf("where = %q", where)
	}
}

func TestFileBackupKeepOneNeverDeletesTheNewest(t *testing.T) {
	dir := t.TempDir()
	// An old backup with a timestamp later than the new one (clock skew)
	// is still deleted; the one just written is kept.
	if err := os.WriteFile(filepath.Join(dir, "app_backup_v1_29990101000000.dump"), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	b := db.FileBackup{Dir: dir, PgDump: fakePgDump(t, false), Keep: 1}
	where, _, err := b.Save(context.Background(), "postgres://u@localhost/app", "app", "app_backup_v2_20260101000000")
	if err != nil {
		t.Fatal(err)
	}
	got, _ := filepath.Glob(filepath.Join(dir, "*"))
	if len(got) != 1 || got[0] != where {
		t.Errorf("left %v, want only %s", got, where)
	}
}

func TestFailedFileBackupDeletesNothing(t *testing.T) {
	dir := t.TempDir()
	old := filepath.Join(dir, "app_backup_v1_20250101000000.dump")
	if err := os.WriteFile(old, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	b := db.FileBackup{Dir: dir, PgDump: fakePgDump(t, true), Keep: 1}
	if _, _, err := b.Save(context.Background(), "postgres://u@localhost/app", "app", "app_backup_v2_20260101000000"); err == nil {
		t.Fatal("want an error")
	}
	if _, err := os.Stat(old); err != nil {
		t.Errorf("old backup deleted after a failed backup: %v", err)
	}
}
