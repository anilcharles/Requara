package api

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/runner"
)

// Sends that run at the same time and whose scripts set different
// collection variables keep every change (#386). Both places a collection's
// variables live are covered: a collection's own row, and an API's settings
// row, including the first save that creates that row.
func TestConcurrentCollectionVarsKeepEveryKey(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	p := &Principal{Kind: "user", UserID: "olivia", WorkspaceID: ws, MemberRole: "owner"}

	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)
	want(t, e.call(owner, "PUT", "/api/collections/"+c.ID+"/settings", map[string]any{
		"variables": []map[string]any{{"key": "kept", "value": "old", "enabled": true}},
		"auth":      map[string]any{"type": "inherit"},
	}), http.StatusOK)

	var apiID string
	e.scan(&apiID, `INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1, 'Payments', 'payments', '{}') RETURNING id::text`, ws)

	const senders = 8
	for _, target := range []struct{ name, id string }{{"collection", c.ID}, {"api", apiID}} {
		t.Run(target.name, func(t *testing.T) {
			var wg sync.WaitGroup
			start := make(chan struct{})
			errs := make([]error, senders)
			for i := range senders {
				wg.Add(1)
				go func() {
					defer wg.Done()
					<-start
					errs[i] = e.srv.applyCollectionVars(context.Background(), p, target.id,
						map[string]string{fmt.Sprintf("k%d", i): fmt.Sprintf("v%d", i)})
				}()
			}
			close(start)
			wg.Wait()
			for i, err := range errs {
				if err != nil {
					t.Fatalf("send %d: %v", i, err)
				}
			}
			var raw []byte
			e.scan(&raw, `SELECT variables FROM collections WHERE workspace_id=$1 AND (id::text=$2 OR api_id::text=$2)`, ws, target.id)
			var vars []runner.KV
			if err := json.Unmarshal(raw, &vars); err != nil {
				t.Fatal(err)
			}
			got := map[string]string{}
			for _, v := range vars {
				got[v.Key] = v.Value
			}
			for i := range senders {
				k := fmt.Sprintf("k%d", i)
				if got[k] != fmt.Sprintf("v%d", i) {
					keys := make([]string, 0, len(got))
					for k := range got {
						keys = append(keys, k)
					}
					sort.Strings(keys)
					t.Fatalf("%s lost %s; stored keys: %v", target.name, k, keys)
				}
			}
			if target.name == "collection" && got["kept"] != "old" {
				t.Errorf("the existing variable changed: %q", got["kept"])
			}
			if len(vars) != len(got) {
				t.Errorf("a key is stored twice: %d entries, %d keys", len(vars), len(got))
			}
		})
	}
}

// A collection (or API) deleted while a send ran is not an error: its
// variables are not stored, the send shows no error and nothing is audited.
// Each way the delete can land is covered: before the send stores anything,
// between reading the settings and locking the row, and (for an API without
// a settings row) before that row is created.
func TestCollectionVarsOfADeletedCollection(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	p := &Principal{Kind: "user", UserID: "olivia", WorkspaceID: ws, MemberRole: "owner"}
	ctx := context.Background()
	changes := map[string]string{"cursor": "v"}
	audited := func(id string) int {
		return e.count(`SELECT count(*) FROM audit_events WHERE action='collection.variables_set_by_script' AND target_id=$1`, id)
	}
	newCollection := func() string {
		var c struct{ ID string }
		decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &c)
		return c.ID
	}
	newAPI := func(slug string) string {
		var id string
		e.scan(&id, `INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1, 'Payments', $2, '{}') RETURNING id::text`, ws, slug)
		return id
	}
	// deleteWhileWaiting holds the row with lockSQL, starts the store, waits
	// until it is blocked on that lock, then deletes the row and lets it go.
	deleteWhileWaiting := func(t *testing.T, id, lockSQL, deleteSQL string) error {
		t.Helper()
		tx, err := e.db.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer tx.Rollback(ctx)
		if _, err := tx.Exec(ctx, lockSQL, id); err != nil {
			t.Fatal(err)
		}
		done := make(chan error, 1)
		go func() { done <- e.srv.storeCollectionVars(ctx, p, id, changes) }()
		deadline := time.Now().Add(10 * time.Second)
		for e.count(`SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock' AND datname=current_database()`) == 0 {
			if time.Now().After(deadline) {
				t.Fatal("the store never waited on the lock")
			}
			time.Sleep(10 * time.Millisecond)
		}
		if _, err := tx.Exec(ctx, deleteSQL, id); err != nil {
			t.Fatal(err)
		}
		if err := tx.Commit(ctx); err != nil {
			t.Fatal(err)
		}
		return <-done
	}

	t.Run("deleted before the store", func(t *testing.T) {
		id := newCollection()
		want(t, e.call(owner, "DELETE", "/api/collections/"+id, nil), http.StatusNoContent)
		if err := e.srv.storeCollectionVars(ctx, p, id, changes); err != nil {
			t.Fatalf("error: %v", err)
		}
		if n := audited(id); n != 0 {
			t.Errorf("%d audit rows", n)
		}
	})

	t.Run("deleted before the row lock", func(t *testing.T) {
		id := newCollection()
		err := deleteWhileWaiting(t, id,
			`SELECT 1 FROM collections WHERE id=$1::uuid FOR UPDATE`,
			`DELETE FROM collections WHERE id=$1::uuid`)
		if err != nil {
			t.Fatalf("error: %v", err)
		}
		if n := audited(id); n != 0 {
			t.Errorf("%d audit rows", n)
		}
	})

	t.Run("API deleted before its row is made", func(t *testing.T) {
		id := newAPI("deleted-api")
		err := deleteWhileWaiting(t, id,
			`SELECT 1 FROM apis WHERE id=$1::uuid FOR UPDATE`,
			`DELETE FROM apis WHERE id=$1::uuid`)
		if err != nil {
			t.Fatalf("error: %v", err)
		}
		if n := audited(id); n != 0 {
			t.Errorf("%d audit rows", n)
		}
		if n := e.count(`SELECT count(*) FROM collections WHERE api_id::text=$1`, id); n != 0 {
			t.Errorf("%d settings rows made for a deleted API", n)
		}
	})

	t.Run("collection still there", func(t *testing.T) {
		id := newCollection()
		if err := e.srv.storeCollectionVars(ctx, p, id, changes); err != nil {
			t.Fatal(err)
		}
		if n := audited(id); n != 1 {
			t.Errorf("%d audit rows, want 1", n)
		}
	})
}
