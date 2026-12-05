package api

import (
	"encoding/json"
	"net/http"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/runner"
)

func newCollection(t *testing.T, e *testEnv, token, name string) string {
	t.Helper()
	var c struct{ ID, Name string }
	decode(t, e.call(token, "POST", "/api/collections", map[string]any{"name": name}), http.StatusCreated, &c)
	if c.ID == "" || c.Name != strings.TrimSpace(name) {
		t.Fatalf("created %+v", c)
	}
	return c.ID
}

func TestCollectionCreateListRenameDelete(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	first := newCollection(t, e, owner, "  Orders  ") // the name is trimmed
	second := newCollection(t, e, owner, "Billing")

	var tr tree
	decode(t, e.call(owner, "GET", "/api/collections", nil), http.StatusOK, &tr)
	if len(tr) != 2 || tr[0].ID != first || tr[0].Name != "Orders" || tr[1].ID != second || tr[0].Kind != "collection" {
		t.Fatalf("tree in creation order: %+v", tr)
	}
	if tr[0].Folders == nil {
		t.Error("an empty collection's folders must be [], not null")
	}

	want(t, e.call(owner, "PATCH", "/api/collections/"+first, map[string]any{"name": " Orders v2 "}), http.StatusNoContent)
	decode(t, e.call(owner, "GET", "/api/collections", nil), http.StatusOK, &tr)
	if tr[0].Name != "Orders v2" {
		t.Errorf("name after rename = %q", tr[0].Name)
	}

	// Deleting a collection takes its requests and their examples with it.
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "In it", "collectionId": first}), http.StatusCreated, &d)
	want(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/examples", map[string]any{"name": "ok", "status": 200}), http.StatusCreated)
	want(t, e.call(owner, "DELETE", "/api/collections/"+first, nil), http.StatusNoContent)
	decode(t, e.call(owner, "GET", "/api/collections", nil), http.StatusOK, &tr)
	if len(tr) != 1 || tr[0].ID != second {
		t.Errorf("tree after delete: %+v", tr)
	}
	want(t, e.call(owner, "GET", "/api/requests/"+d.ID, nil), http.StatusNotFound)
	if n := e.count(`SELECT count(*) FROM request_examples`); n != 0 {
		t.Errorf("%d examples left behind", n)
	}
}

func TestCollectionRefusals(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newCollection(t, e, owner, "Orders")
	const missing = "/api/collections/00000000-0000-0000-0000-000000000000"

	want(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "   "}), http.StatusBadRequest)
	want(t, e.call(owner, "POST", "/api/collections", "nope"), http.StatusBadRequest)
	want(t, e.call(owner, "PATCH", "/api/collections/"+id, map[string]any{"name": ""}), http.StatusBadRequest)
	want(t, e.call(owner, "PATCH", missing, map[string]any{"name": "x"}), http.StatusNotFound)
	want(t, e.call(owner, "GET", missing+"/settings", nil), http.StatusNotFound)
	want(t, e.call(owner, "PUT", missing+"/settings", map[string]any{"name": "x"}), http.StatusNotFound)
	want(t, e.call(owner, "GET", missing+"/export", nil), http.StatusNotFound)
	want(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "har", "data": "{}"}), http.StatusBadRequest)
	want(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "postman", "data": "not json"}), http.StatusBadRequest)
	if n := e.count(`SELECT count(*) FROM collections`); n != 1 {
		t.Errorf("%d collections, want only the one created", n)
	}
}

func TestCollectionSettingsSavedIsWhatIsLoaded(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newCollection(t, e, owner, "Orders")

	var fresh collectionSettings
	decode(t, e.call(owner, "GET", "/api/collections/"+id+"/settings", nil), http.StatusOK, &fresh)
	same(t, "a new collection's settings", fresh, collectionSettings{ID: id, Kind: "collection", Name: "Orders",
		Variables: []runner.KV{}, Auth: runner.Auth{Type: "inherit"}})

	in := collectionSettings{Name: "Orders API", Description: "Everything about orders\nline two",
		Variables: []runner.KV{{Key: "base_url", Value: "https://api.test", Enabled: true}, {Key: "off", Value: "x", Description: "unused"}},
		Auth:      runner.Auth{Type: "basic", Username: "u", Password: "{{pw}}"},
		PreScript: "console.log('pre')", PostScript: "console.log('post')"}
	var saved, loaded collectionSettings
	decode(t, e.call(owner, "PUT", "/api/collections/"+id+"/settings", in), http.StatusOK, &saved)
	decode(t, e.call(owner, "GET", "/api/collections/"+id+"/settings", nil), http.StatusOK, &loaded)
	expect := in
	expect.ID, expect.Kind = id, "collection"
	same(t, "save response", saved, expect)
	same(t, "loaded", loaded, expect)

	// Leaving things out: the name is kept, the rest is cleared.
	var emptied collectionSettings
	decode(t, e.call(owner, "PUT", "/api/collections/"+id+"/settings", map[string]any{}), http.StatusOK, &emptied)
	same(t, "after an empty save", emptied, collectionSettings{ID: id, Kind: "collection", Name: "Orders API",
		Variables: []runner.KV{}, Auth: runner.Auth{Type: "inherit"}})
}

func TestAPISettingsLiveInTheirOwnRow(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	var apiID string
	e.scan(&apiID, `INSERT INTO apis (workspace_id, name, slug, draft_spec) VALUES ($1, 'Payments', 'payments', '{}') RETURNING id::text`, ws)

	var got collectionSettings
	decode(t, e.call(owner, "GET", "/api/collections/"+apiID+"/settings", nil), http.StatusOK, &got)
	if got.Kind != "api" || got.Name != "Payments" || got.ID != apiID {
		t.Errorf("settings never saved: %+v", got)
	}
	for i := 0; i < 2; i++ { // the second save updates the same row
		decode(t, e.call(owner, "PUT", "/api/collections/"+apiID+"/settings", map[string]any{
			"name": "Ignored", "variables": []map[string]any{{"key": "v", "value": "1", "enabled": true}},
		}), http.StatusOK, &got)
	}
	if got.Kind != "api" || got.Name != "Payments" || got.ID != apiID || len(got.Variables) != 1 {
		t.Errorf("after saving: %+v", got)
	}
	if n := e.count(`SELECT count(*) FROM collections WHERE api_id::text = $1`, apiID); n != 1 {
		t.Errorf("%d settings rows for the API, want 1", n)
	}
	// An API's row is not a collection someone can rename or delete.
	want(t, e.call(owner, "PATCH", "/api/collections/"+apiID, map[string]any{"name": "x"}), http.StatusNotFound)
	want(t, e.call(owner, "DELETE", "/api/collections/"+apiID, nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM collections WHERE api_id::text = $1`, apiID); n != 1 {
		t.Error("DELETE /api/collections/{api id} removed the API's settings")
	}
}

func TestExamples(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "r"}), http.StatusCreated, &d)

	var made struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/examples", map[string]any{
		"name": "Not found", "status": 404, "body": `{"error":"nope"}`,
		"headers": []map[string]any{{"key": "Content-Type", "value": "application/json", "enabled": true}},
	}), http.StatusCreated, &made)
	want(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/examples", map[string]any{"name": " "}), http.StatusCreated)

	var list []exampleOut
	decode(t, e.call(owner, "GET", "/api/requests/"+d.ID+"/examples", nil), http.StatusOK, &list)
	if len(list) != 2 {
		t.Fatalf("%d examples, want 2", len(list))
	}
	if x := list[0]; x.ID != made.ID || x.Name != "Not found" || x.Status != 404 || x.Body != `{"error":"nope"}` ||
		len(x.Headers) != 1 || x.Headers[0].Key != "Content-Type" {
		t.Errorf("first example: %+v", x)
	}
	if x := list[1]; x.Name != "Example" || x.Headers == nil {
		t.Errorf("an unnamed example: %+v", x)
	}

	want(t, e.call(owner, "DELETE", "/api/examples/"+made.ID, nil), http.StatusNoContent)
	decode(t, e.call(owner, "GET", "/api/requests/"+d.ID+"/examples", nil), http.StatusOK, &list)
	if len(list) != 1 || list[0].ID == made.ID {
		t.Errorf("after delete: %+v", list)
	}
	want(t, e.call(owner, "POST", "/api/requests/00000000-0000-0000-0000-000000000000/examples", map[string]any{"name": "x"}), http.StatusNotFound)
}

func TestImportThenExportPostman(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	postman := `{
	  "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
	  "variable": [{"key": "base", "value": "https://shop.test"}],
	  "item": [
	    {"name": "Orders", "item": [
	      {"name": "List orders", "request": {"method": "GET", "url": {"raw": "{{base}}/orders?limit=5", "query": [{"key": "limit", "value": "5"}]},
	        "header": [{"key": "Accept", "value": "application/json"}]}},
	      {"name": "Create order", "request": {"method": "POST", "url": "{{base}}/orders",
	        "body": {"mode": "raw", "raw": "{\"sku\":\"A1\"}", "options": {"raw": {"language": "json"}}}}}
	    ]}
	  ]
	}`
	var imported struct {
		ID, Name string
		Requests int
	}
	decode(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "postman", "data": postman}), http.StatusCreated, &imported)
	if imported.Name != "Shop" || imported.Requests != 2 {
		t.Fatalf("imported %+v", imported)
	}
	var tr tree
	decode(t, e.call(owner, "GET", "/api/collections", nil), http.StatusOK, &tr)
	names, ok := tr.find(imported.ID)
	if !ok {
		t.Fatalf("the imported collection is not in the tree: %+v", tr)
	}
	same(t, "imported requests, in file order", names, []string{"List orders", "Create order"})
	var body string
	e.scan(&body, `SELECT body FROM requests WHERE collection_id::text = $1 AND name = 'Create order'`, imported.ID)
	if body != `{"sku":"A1"}` {
		t.Errorf("imported body = %q", body)
	}

	rec := e.call(owner, "GET", "/api/collections/"+imported.ID+"/export", nil)
	want(t, rec, http.StatusOK)
	if cd := rec.Header().Get("Content-Disposition"); !strings.Contains(cd, "shop.postman_collection.json") {
		t.Errorf("Content-Disposition = %q", cd)
	}
	var exported struct {
		Info struct{ Name string }
		Item []struct {
			Name string
			Item []struct{ Name string }
		}
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &exported); err != nil {
		t.Fatalf("export is not JSON: %v", err)
	}
	if exported.Info.Name != "Shop" || len(exported.Item) != 1 || exported.Item[0].Name != "Orders" || len(exported.Item[0].Item) != 2 {
		t.Errorf("exported: %+v", exported)
	}

	// What was exported imports again with the same requests.
	var again struct{ Requests int }
	decode(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"data": rec.Body.String()}), http.StatusCreated, &again)
	if again.Requests != 2 {
		t.Errorf("re-import: %d requests, want 2", again.Requests)
	}

	// Export as files, and back.
	zip := e.call(owner, "GET", "/api/collections/"+imported.ID+"/export?format=files", nil)
	want(t, zip, http.StatusOK)
	if ct := zip.Header().Get("Content-Type"); ct != "application/zip" || !strings.HasPrefix(zip.Body.String(), "PK") {
		t.Errorf("files export: Content-Type %q", ct)
	}
}

func TestImportCurl(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	other := e.workspace("Other")
	var foreign string
	e.scan(&foreign, `INSERT INTO collections (workspace_id, name) VALUES ($1, 'Theirs') RETURNING id::text`, other)
	mine := newCollection(t, e, owner, "Mine")
	const curl = `curl -X POST https://api.test/v1/things -H 'X-One: 1' -d '{"a":1}'`

	var out struct{ RequestID, Name string }
	decode(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "curl", "data": curl, "collectionId": mine}), http.StatusCreated, &out)
	var d requestDoc
	decode(t, e.call(owner, "GET", "/api/requests/"+out.RequestID, nil), http.StatusOK, &d)
	if d.Method != "POST" || d.URL != "https://api.test/v1/things" || d.Body != `{"a":1}` || d.CollectionID == nil || *d.CollectionID != mine {
		t.Errorf("imported request: %+v", d)
	}

	// Another workspace's collection is not a place to import into: the
	// request lands in Scratch instead.
	decode(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "curl", "data": curl, "collectionId": foreign}), http.StatusCreated, &out)
	decode(t, e.call(owner, "GET", "/api/requests/"+out.RequestID, nil), http.StatusOK, &d)
	if d.CollectionID != nil || d.Folder != "Scratch" {
		t.Errorf("collection %v folder %q, want a loose request in Scratch", d.CollectionID, d.Folder)
	}
	if n := e.count(`SELECT count(*) FROM requests WHERE collection_id::text = $1`, foreign); n != 0 {
		t.Errorf("%d requests were put in another workspace's collection", n)
	}
	want(t, e.call(owner, "POST", "/api/collections/import", map[string]any{"format": "curl", "data": "wget x"}), http.StatusBadRequest)
}
