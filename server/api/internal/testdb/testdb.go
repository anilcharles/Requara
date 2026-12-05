// Package testdb gives tests a real, throwaway Postgres database.
//
// Tests read the server to use from REQUARA_TEST_DATABASE_URL. Each call
// creates a new database with a random name on that server and drops it when
// the test ends, so a test never sees development data and can run next to a
// dev server on the same Postgres.
//
// Without the variable the test is skipped; with REQUARA_TEST_DATABASE_REQUIRED=1
// (CI sets it) it fails instead, so a missing database can't pass unnoticed.
package testdb

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"net/url"
	"os"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

const (
	// URLVar names the Postgres server tests may create databases on.
	URLVar = "REQUARA_TEST_DATABASE_URL"
	// RequiredVar turns the skip into a failure when set to 1 or true.
	RequiredVar = "REQUARA_TEST_DATABASE_REQUIRED"
)

const howTo = URLVar + " is not set, so tests that need Postgres don't run. " +
	"Start one with ./dev/scripts/dev-up.sh and set " +
	URLVar + "=postgres://requara:requara@localhost:5433/requara?sslmode=disable " +
	"(each test creates its own database there and drops it afterwards)."

// New returns a pool on a new, empty database. It skips the test when no
// test Postgres is configured.
func New(t testing.TB) *pgxpool.Pool {
	t.Helper()
	base := os.Getenv(URLVar)
	if base == "" {
		if v := os.Getenv(RequiredVar); v == "1" || v == "true" {
			t.Fatal(howTo + " " + RequiredVar + " is set, so this is a failure, not a skip.")
		}
		t.Skip(howTo)
	}
	u, err := url.Parse(base)
	if err != nil {
		t.Fatalf("%s: %v", URLVar, err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()

	suffix := make([]byte, 8)
	if _, err := rand.Read(suffix); err != nil {
		t.Fatal(err)
	}
	name := "requara_test_" + hex.EncodeToString(suffix)
	admin, err := pgx.Connect(ctx, base)
	if err != nil {
		t.Fatalf("connect to %s: %v", URLVar, err)
	}
	// The name is ours (hex only), so it is safe to put in the statement.
	_, err = admin.Exec(ctx, `CREATE DATABASE `+name)
	_ = admin.Close(ctx)
	if err != nil {
		t.Fatalf("create test database: %v", err)
	}

	own := *u
	own.Path = "/" + name
	pool, err := db.Open(ctx, own.String())
	if err != nil {
		drop(base, name)
		t.Fatalf("open test database: %v", err)
	}
	t.Cleanup(func() {
		pool.Close()
		if err := drop(base, name); err != nil {
			t.Errorf("drop test database %s: %v", name, err)
		}
	})
	return pool
}

// Migrated returns a pool on a new database with the schema applied.
func Migrated(t testing.TB) *pgxpool.Pool {
	t.Helper()
	pool := New(t)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatalf("migrate test database: %v", err)
	}
	return pool
}

func drop(base, name string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	admin, err := pgx.Connect(ctx, base)
	if err != nil {
		return err
	}
	defer admin.Close(ctx)
	_, err = admin.Exec(ctx, `DROP DATABASE IF EXISTS `+name+` WITH (FORCE)`)
	return err
}
