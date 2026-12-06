package db

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"log/slog"
	"net/url"
	"path"
	"strconv"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Start backs the database up when its schema is older than this build,
// then opens the pool and migrates. A failed backup stops here, before any
// migration, so a self-hoster can always go back to the version they ran.
func Start(ctx context.Context, dbURL string) (*pgxpool.Pool, error) {
	if _, err := BackupIfOlder(ctx, dbURL, time.Now()); err != nil {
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
// fresh database that has never been migrated.
func SchemaVersion(ctx context.Context, conn *pgx.Conn) (version int64, ok bool, err error) {
	var exists bool
	if err := conn.QueryRow(ctx, `SELECT to_regclass('public.goose_db_version') IS NOT NULL`).Scan(&exists); err != nil {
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

// BackupIfOlder copies the database to a new database on the same Postgres
// server (CREATE DATABASE … TEMPLATE) when its schema is older than this
// build. It returns the backup's name, or "" when no backup was needed.
//
// The copy lives next to the original, in Postgres's own data volume: the
// server image is distroless (no pg_dump) and has no volume of its own.
// Postgres only copies a database nobody else is connected to, so this runs
// before the server opens its pool; another server still connected makes it
// fail, and then nothing is migrated.
func BackupIfOlder(ctx context.Context, dbURL string, now time.Time) (string, error) {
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
		"database", source, "schema_version", version, "target_version", latest, "backup", name)
	if err := copyDatabase(ctx, dbURL, source, name); err != nil {
		return "", err
	}
	slog.Info("database backup taken",
		"backup", "postgres database "+name+" on the same server",
		"go_back", fmt.Sprintf("stop the server, then in psql (connected to another database such as postgres): "+
			"ALTER DATABASE %s RENAME TO %s; ALTER DATABASE %s RENAME TO %s; then start the previous image (e.g. :latest)",
			pgx.Identifier{source}.Sanitize(), pgx.Identifier{source + "_new"}.Sanitize(),
			pgx.Identifier{name}.Sanitize(), pgx.Identifier{source}.Sanitize()))
	return name, nil
}

func backupName(source string, version int64, now time.Time) string {
	suffix := fmt.Sprintf("_backup_v%d_%s", version, now.UTC().Format("20060102150405"))
	if max := 63 - len(suffix); len(source) > max {
		source = source[:max]
	}
	return source + suffix
}

func copyDatabase(ctx context.Context, dbURL, source, target string) error {
	u, err := url.Parse(dbURL)
	if err != nil {
		return err
	}
	// Connect to the maintenance database: a database can't be copied while
	// we are connected to it.
	u.Path = path.Join("/", "postgres")
	admin, err := pgx.Connect(ctx, u.String())
	if err != nil {
		return fmt.Errorf("connect to the postgres database to take the backup: %w", err)
	}
	defer admin.Close(ctx)
	_, err = admin.Exec(ctx, `CREATE DATABASE `+pgx.Identifier{target}.Sanitize()+
		` TEMPLATE `+pgx.Identifier{source}.Sanitize())
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) && pgErr.Code == "55006" {
		return fmt.Errorf("copy %s to %s: other sessions are connected to %s (stop other Requara servers first): %w", source, target, source, err)
	}
	if err != nil {
		return fmt.Errorf("copy %s to %s: %w", source, target, err)
	}
	return nil
}
