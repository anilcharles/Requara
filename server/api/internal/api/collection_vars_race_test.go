package api

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"sort"
	"sync"
	"testing"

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
