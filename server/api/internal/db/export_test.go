package db

import (
	"context"

	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/jackc/pgx/v5/stdlib"
	"github.com/pressly/goose/v3"
)

// Test hooks for package db_test.
var BackupName = backupName

// MigrateTo applies Requara's migrations only up to version.
func MigrateTo(ctx context.Context, pool *pgxpool.Pool, version int64) error {
	goose.SetBaseFS(migrations)
	goose.SetLogger(goose.NopLogger())
	if err := goose.SetDialect("postgres"); err != nil {
		return err
	}
	return goose.UpToContext(ctx, stdlib.OpenDBFromPool(pool), "migrations", version)
}
