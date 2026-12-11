package db

import (
	"context"
	"fmt"
	"io/fs"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Start backs the database up with backup when its schema is older than
// this build, then opens the pool and migrates. A failed backup stops here,
// before any migration, so a self-hoster can always go back to the version
// they ran. A nil backup takes none.
func Start(ctx context.Context, dbURL string, backup Backup) (*pgxpool.Pool, error) {
	if _, err := BackupIfOlder(ctx, dbURL, backup, time.Now()); err != nil {
		return nil, fmt.Errorf("backup before migration failed, not migrating: %w", err)
	}
	pool, err := Open(ctx, dbURL)
	if err != nil {
		return nil, err
	}
	if err := Migrate(ctx, pool); err != nil {
		pool.Close()
		return nil, err
	}
	return pool, nil
}

// LatestVersion is the newest goose migration built into this binary.
func LatestVersion() (int64, error) {
	entries, err := fs.ReadDir(migrations, "migrations")
	if err != nil {
		return 0, err
	}
	var latest int64
	for _, e := range entries {
		head, _, _ := strings.Cut(e.Name(), "_")
		if v, err := strconv.ParseInt(head, 10, 64); err == nil && v > latest {
			latest = v
		}
	}
	return latest, nil
}

// SchemaVersion returns the database's goose version; ok is false for a
// fresh database that has never been migrated. Like goose, it finds the
// version table through the connection's search_path, so a table that
// lives outside public is still seen.
func SchemaVersion(ctx context.Context, conn *pgx.Conn) (version int64, ok bool, err error) {
	var exists bool
	if err := conn.QueryRow(ctx, `SELECT to_regclass('goose_db_version') IS NOT NULL`).Scan(&exists); err != nil {
		return 0, false, err
	}
	if !exists {
		return 0, false, nil
	}
	var v *int64
	if err := conn.QueryRow(ctx, `SELECT max(version_id) FROM goose_db_version WHERE is_applied`).Scan(&v); err != nil {
		return 0, false, err
	}
	if v == nil || *v == 0 {
		return 0, false, nil
	}
	return *v, true, nil
}

// BackupIfOlder takes a backup with b when the database's schema is older
// than this build. It returns where the backup went, or "" when none was
// needed (fresh or current schema, or b is nil).
func BackupIfOlder(ctx context.Context, dbURL string, b Backup, now time.Time) (string, error) {
	if b == nil {
		return "", nil
	}
	latest, err := LatestVersion()
	if err != nil {
		return "", err
	}
	conn, err := pgx.Connect(ctx, dbURL)
	if err != nil {
		return "", fmt.Errorf("postgres: %w", err)
	}
	version, ok, err := SchemaVersion(ctx, conn)
	source := conn.Config().Database
	_ = conn.Close(ctx)
	if err != nil {
		return "", err
	}
	if !ok || version >= latest {
		return "", nil
	}

	name := backupName(source, version, now)
	slog.Info("database schema is older than this version; backing it up before migrating",
		"database", source, "schema_version", version, "target_version", latest, "method", b.Method(), "backup", name)
	where, restore, err := b.Save(ctx, dbURL, source, name)
	if err != nil {
		return "", err
	}
	slog.Info("database backup taken", "method", b.Method(), "backup", where, "go_back", restore)
	return where, nil
}

func backupName(source string, version int64, now time.Time) string {
	suffix := fmt.Sprintf("_backup_v%d_%s", version, now.UTC().Format("20060102150405"))
	if max := 63 - len(suffix); len(source) > max {
		source = source[:max]
	}
	return source + suffix
}
