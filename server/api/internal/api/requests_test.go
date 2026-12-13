package api

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/jackc/pgx/v5/pgconn"
)

func fullRequest() requestDoc {
	no := false
	return requestDoc{
		Kind: "http", Folder: "Users", Name: "List users", Method: "post", URL: "{{base_url}}/v1/users",
		Params:   []runner.KV{{Key: "limit", Value: "20", Enabled: true}, {Key: "cursor", Value: "{{next}}", Description: "next page", Enabled: false}},
		Headers:  []runner.KV{{Key: "Accept", Value: "application/json", Enabled: true}},
		BodyMode: "json", Body: "{\n  \"name\": \"Zoë\",\n  \"emoji\": \"✓\"\n}",
		Auth:      runner.Auth{Type: "bearer", Token: "{{secret_key}}"},
		PreScript: "env.set('a', '1');", PostScript: "test('ok', () => expect(res.status).toBe(200));",
		Settings: runner.Settings{FollowRedirects: &no, TimeoutMs: 1500},
		FormData: []runner.FormField{{Key: "file", Value: "aGVsbG8=", Type: "file", FileName: "hello.txt", ContentType: "text/plain", Enabled: true}},
		BodyFile: &runner.File{Name: "blob.bin", ContentType: "application/octet-stream", Data: "AAEC"},
		Messages: json.RawMessage(`[{"name":"ping","body":"{}"}]`),
	}
}

// comparable drops what the server sets itself, and the raw messages
// (compared apart, as JSON).
func comparable(d requestDoc) requestDoc {
	d.ID, d.UpdatedAt, d.Messages = "", time.Time{}, nil
	return d
}

func TestRequestSavedIsWhatIsLoaded(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	in := fullRequest()

	var created requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", in), http.StatusCreated, &created)
	if created.ID == "" || created.UpdatedAt.IsZero() {
		t.Fatalf("no id or timestamp: %+v", created)
	}
	var loaded requestDoc
	decode(t, e.call(owner, "GET", "/api/requests/"+created.ID, nil), http.StatusOK, &loaded)

	expect := in
	expect.Method = "POST" // stored in upper case
	for name, got := range map[string]requestDoc{"create response": created, "loaded": loaded} {
		same(t, name, comparable(got), comparable(expect))
		var gm, wm any
		_ = json.Unmarshal(got.Messages, &gm)
		_ = json.Unmarshal(in.Messages, &wm)
		same(t, name+" messages", gm, wm)
	}
}

func TestRequestCreateDefaults(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"kind": "something-else"}), http.StatusCreated, &d)
	if d.Name != "Untitled request" || d.Method != "GET" || d.BodyMode != "none" || d.Auth.Type != "inherit" || d.Kind != "http" {
		t.Errorf("defaults: %+v", d)
	}
	if d.Params == nil || d.Headers == nil || d.FormData == nil || d.BodyFile != nil || string(d.Messages) != "[]" {
		t.Errorf("empty lists must be [] and no body file: params=%v headers=%v form=%v file=%v messages=%s", d.Params, d.Headers, d.FormData, d.BodyFile, d.Messages)
	}
	if d.APIID != nil || d.CollectionID != nil {
		t.Errorf("a loose request belongs to no API or collection: %+v", d)
	}

	var ws requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"kind": "websocket", "url": "wss://echo.test"}), http.StatusCreated, &ws)
	if ws.Kind != "websocket" {
		t.Errorf("kind = %q, want websocket", ws.Kind)
	}
}

func TestRequestUpdate(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", fullRequest()), http.StatusCreated, &d)

	change := requestDoc{Name: "Renamed", Method: "patch", URL: "https://api.test/v2", BodyMode: "none",
		Headers: []runner.KV{{Key: "X-New", Value: "1", Enabled: true}}, Auth: runner.Auth{Type: "none"}}
	var updated requestDoc
	decode(t, e.call(owner, "PUT", "/api/requests/"+d.ID, change), http.StatusOK, &updated)
	var loaded requestDoc
	decode(t, e.call(owner, "GET", "/api/requests/"+d.ID, nil), http.StatusOK, &loaded)

	for name, got := range map[string]requestDoc{"update response": updated, "loaded": loaded} {
		if got.Name != "Renamed" || got.Method != "PATCH" || got.URL != "https://api.test/v2" || got.Auth.Type != "none" || got.Body != "" {
			t.Errorf("%s: %+v", name, got)
		}
		same(t, name+" headers", got.Headers, change.Headers)
		// The update replaces every list: what was not sent is gone.
		if len(got.Params) != 0 || len(got.FormData) != 0 || got.BodyFile != nil || got.PreScript != "" {
			t.Errorf("%s keeps old values: params=%v form=%v file=%v pre=%q", name, got.Params, got.FormData, got.BodyFile, got.PreScript)
		}
		// An empty folder leaves the request where it is.
		if got.Folder != "Users" {
			t.Errorf("%s: folder = %q, want it kept", name, got.Folder)
		}
	}
	if !loaded.UpdatedAt.After(d.UpdatedAt) {
		t.Errorf("updatedAt did not move: %v → %v", d.UpdatedAt, loaded.UpdatedAt)
	}

	change.Folder = "Admin"
	decode(t, e.call(owner, "PUT", "/api/requests/"+d.ID, change), http.StatusOK, &updated)
	if updated.Folder != "Admin" {
		t.Errorf("folder = %q, want Admin", updated.Folder)
	}
}

func TestRequestDelete(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var d, kept requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "Gone"}), http.StatusCreated, &d)
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "Kept"}), http.StatusCreated, &kept)

	want(t, e.call(owner, "DELETE", "/api/requests/"+d.ID, nil), http.StatusNoContent)
	want(t, e.call(owner, "GET", "/api/requests/"+d.ID, nil), http.StatusNotFound)
	want(t, e.call(owner, "GET", "/api/requests/"+kept.ID, nil), http.StatusOK)
	// Deleting what is already gone is not an error.
	want(t, e.call(owner, "DELETE", "/api/requests/"+d.ID, nil), http.StatusNoContent)
}

func TestRequestsAreListedInTheTree(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var col struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "Orders"}), http.StatusCreated, &col)
	for _, r := range []map[string]any{
		{"name": "First", "collectionId": col.ID, "folder": "A"},
		{"name": "Second", "collectionId": col.ID, "folder": "A"},
		{"name": "Socket", "collectionId": col.ID, "folder": "B", "kind": "websocket"},
		{"name": "Loose", "method": "delete"},
	} {
		want(t, e.call(owner, "POST", "/api/requests", r), http.StatusCreated)
	}
	var tr tree
	decode(t, e.call(owner, "GET", "/api/collections", nil), http.StatusOK, &tr)
	if len(tr) != 2 || tr[0].Kind != "collection" || tr[0].Name != "Orders" || tr[1].Kind != "scratch" {
		t.Fatalf("tree: %+v", tr)
	}
	names, _ := tr.find(col.ID)
	same(t, "requests in creation order", names, []string{"First", "Second", "Socket"})
	if f := tr[0].Folders; len(f) != 2 || f[0].Name != "A" || f[1].Name != "B" || f[1].Requests[0].Method != "WS" {
		t.Errorf("folders: %+v", f)
	}
	if r := tr[1].Folders[0].Requests[0]; r.Name != "Loose" || r.Method != "DELETE" {
		t.Errorf("scratch: %+v", r)
	}
}

// A request can't be attached to another workspace's API, and a stray row that
// is can't show in the tree.
func TestRequestCannotUseAnotherWorkspacesAPI(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	other := e.user("otto")
	ws2 := e.workspace("Other")
	e.join(ws2, "otto", "owner")
	var api struct {
		ID string `json:"id"`
	}
	decode(t, e.call(other, "POST", "/api/apis", map[string]any{"name": "Theirs", "startFrom": "template"}), http.StatusCreated, &api)
	rec := e.call(owner, "POST", "/api/requests", map[string]any{"name": "x", "apiId": api.ID})
	want(t, rec, http.StatusBadRequest)
	if errorOf(rec) != "API not found" {
		t.Errorf("error = %q", errorOf(rec))
	}
	// A row that got there some other way still stays out of the owner's tree.
	var mine struct {
		ID string `json:"id"`
	}
	decode(t, e.call(owner, "POST", "/api/apis", map[string]any{"name": "Mine"}), http.StatusCreated, &mine)
	e.exec(`INSERT INTO requests (workspace_id, api_id, name, method, url) SELECT workspace_id, $1::uuid, 'foreign', 'GET', 'x' FROM apis WHERE id::text = $2`, mine.ID, api.ID)
	if e.count(`SELECT count(*) FROM requests WHERE api_id::text = $1 AND name = 'foreign'`, mine.ID) != 1 {
		t.Fatal("setup: the foreign row is missing")
	}
	rec = e.call(owner, "GET", "/api/collections", nil)
	want(t, rec, http.StatusOK)
	if strings.Contains(rec.Body.String(), "foreign") {
		t.Errorf("the tree shows another workspace's request: %s", rec.Body.String())
	}
}

// A database error while saving an API is the server's, not a 400 with its text.
func TestCreateAPIDatabaseErrorIs500(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	e.exec(`ALTER TABLE apis ADD CONSTRAINT apis_never CHECK (false) NOT VALID`)
	rec := e.call(owner, "POST", "/api/apis", map[string]any{"name": "Pets"})
	want(t, rec, http.StatusInternalServerError)
	if errorOf(rec) != "Something went wrong on our side" {
		t.Errorf("error = %q", errorOf(rec))
	}
}

func TestRequestRefusals(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	other := e.workspace("Other")
	var foreign string
	e.scan(&foreign, `INSERT INTO collections (workspace_id, name) VALUES ($1, 'Theirs') RETURNING id::text`, other)

	t.Run("invalid JSON", func(t *testing.T) {
		rec := e.call(owner, "POST", "/api/requests", "{not json")
		want(t, rec, http.StatusBadRequest)
		if !strings.HasPrefix(errorOf(rec), "Invalid JSON") {
			t.Errorf("error = %q", errorOf(rec))
		}
	})
	t.Run("a collection of another workspace", func(t *testing.T) {
		rec := e.call(owner, "POST", "/api/requests", map[string]any{"name": "x", "collectionId": foreign})
		want(t, rec, http.StatusBadRequest)
		if n := e.count(`SELECT count(*) FROM requests WHERE collection_id::text = $1`, foreign); n != 0 {
			t.Errorf("%d requests were put in another workspace's collection", n)
		}
	})
	t.Run("files over the limit", func(t *testing.T) {
		before := e.count(`SELECT count(*) FROM requests`)
		var d requestDoc
		decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "small", "body": "kept"}), http.StatusCreated, &d)
		for name, big := range map[string]requestDoc{
			"body file":   {Name: "big", BodyFile: &runner.File{Data: base64Of(maxRequestFile + 1)}},
			"form fields": {Name: "big", FormData: []runner.FormField{{Key: "a", Type: "file", Value: base64Of(maxRequestFile / 2)}, {Key: "b", Type: "file", Value: base64Of(maxRequestFile/2 + 1)}}},
		} {
			for what, rec := range map[string]*httptest.ResponseRecorder{
				"create": e.call(owner, "POST", "/api/requests", big),
				"update": e.call(owner, "PUT", "/api/requests/"+d.ID, big),
				"send":   e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"draft": big}),
			} {
				// Not want(): it would print megabytes of body on a failure.
				if rec.Code != http.StatusRequestEntityTooLarge || errorOf(rec) != "Files in a request can be up to 10 MB in total" {
					t.Errorf("%s, %s: status %d, error %q; want 413", what, name, rec.Code, errorOf(rec))
				}
			}
		}
		if n := e.count(`SELECT count(*) FROM requests`); n != before+1 {
			t.Errorf("%d requests stored, want only the small one", n-before)
		}
		if n := e.count(`SELECT count(*) FROM requests WHERE id::text = $1 AND body = 'kept'`, d.ID); n != 1 {
			t.Error("a refused update changed the stored request")
		}
		if n := e.count(`SELECT count(*) FROM history`); n != 0 {
			t.Errorf("%d refused sends were run", n)
		}
	})
	t.Run("a body over the cap", func(t *testing.T) {
		before := e.count(`SELECT count(*) FROM requests`)
		var d requestDoc
		decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "small"}), http.StatusCreated, &d)
		// Over the cap for a request with files (16 MB), in a field that the file check does not count.
		huge := map[string]any{"name": "huge", "body": strings.Repeat("A", maxRequestBody)}
		for what, rec := range map[string]*httptest.ResponseRecorder{
			"create": e.call(owner, "POST", "/api/requests", huge),
			"update": e.call(owner, "PUT", "/api/requests/"+d.ID, huge),
			"send":   e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"draft": huge}),
		} {
			want(t, rec, http.StatusRequestEntityTooLarge)
			if errorOf(rec) != "The request is too large: it can be up to 16 MB" {
				t.Errorf("%s: error = %q", what, errorOf(rec))
			}
		}
		if n := e.count(`SELECT count(*) FROM requests`); n != before+1 {
			t.Errorf("%d requests stored, want only the small one", n-before)
		}
	})
	t.Run("other endpoints keep the 5 MB cap", func(t *testing.T) {
		rec := e.call(owner, "POST", "/api/collections", map[string]any{"name": strings.Repeat("A", maxJSONBody)})
		want(t, rec, http.StatusRequestEntityTooLarge)
		if errorOf(rec) != "The request is too large: it can be up to 5 MB" {
			t.Errorf("error = %q", errorOf(rec))
		}
		if n := e.count(`SELECT count(*) FROM collections WHERE length(name) > 1000`); n != 0 {
			t.Errorf("%d oversized collections stored", n)
		}
	})
	t.Run("an id that does not exist", func(t *testing.T) {
		const missing = "/api/requests/00000000-0000-0000-0000-000000000000"
		want(t, e.call(owner, "GET", missing, nil), http.StatusNotFound)
		want(t, e.call(owner, "PUT", missing, map[string]any{"name": "x"}), http.StatusNotFound)
		want(t, e.call(owner, "POST", missing+"/send", nil), http.StatusNotFound)
		want(t, e.call(owner, "GET", "/api/requests/not-a-uuid", nil), http.StatusNotFound)
	})
}

// base64Of is what the web sends for a file of n bytes: padded base64.
func base64Of(n int) string {
	return base64.StdEncoding.EncodeToString(make([]byte, n))
}

func TestRequestTooBigCountsFormFieldsAndTheBodyFile(t *testing.T) {
	ten := base64Of(maxRequestFile) // 13,981,016 characters, two of them padding
	if len(ten) != 13981016 || !strings.HasSuffix(ten, "A==") {
		t.Fatalf("base64 of 10 MB: %d characters ending %q", len(ten), ten[len(ten)-2:])
	}
	half := base64Of(maxRequestFile / 2)
	cases := []struct {
		name string
		doc  requestDoc
		big  bool
	}{
		{"nothing", requestDoc{}, false},
		{"exactly 10 MB", requestDoc{BodyFile: &runner.File{Data: ten}}, false},
		{"exactly 10 MB, unpadded", requestDoc{BodyFile: &runner.File{Data: strings.TrimRight(ten, "=")}}, false},
		{"one byte over", requestDoc{BodyFile: &runner.File{Data: base64Of(maxRequestFile + 1)}}, true},
		{"one byte over, unpadded", requestDoc{BodyFile: &runner.File{Data: strings.TrimRight(base64Of(maxRequestFile+1), "=")}}, true},
		{"fields and file together at 10 MB", requestDoc{BodyFile: &runner.File{Data: half},
			FormData: []runner.FormField{{Value: base64Of(maxRequestFile/2 - 1)}, {Value: base64Of(1)}}}, false},
		{"fields and file together over", requestDoc{BodyFile: &runner.File{Data: half},
			FormData: []runner.FormField{{Value: half}, {Value: base64Of(1)}}}, true},
	}
	for _, c := range cases {
		if got := requestTooBig(&c.doc); got != c.big {
			t.Errorf("%s: requestTooBig = %v, want %v", c.name, got, c.big)
		}
	}
	for n := 0; n < 50; n++ {
		padded := base64Of(n)
		if got := base64Bytes(padded); got != n {
			t.Errorf("base64Bytes of %d padded bytes = %d", n, got)
		}
		if got := base64Bytes(strings.TrimRight(padded, "=")); got != n {
			t.Errorf("base64Bytes of %d unpadded bytes = %d", n, got)
		}
	}
}

// A file of exactly 10 MB, which the web allows, is 13,981,016 base64
// characters with its padding: the server must take it, and refuse one byte more.
func TestRequestTakesAFileOfExactlyTenMB(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var received atomic.Int64
	tg := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n, _ := io.Copy(io.Discard, r.Body)
		received.Store(n)
	}))
	t.Cleanup(tg.Close)
	doc := func(n int) requestDoc {
		return requestDoc{Name: "ten", Method: "POST", URL: tg.URL + "/upload", BodyMode: "binary",
			BodyFile: &runner.File{Name: "ten.bin", Data: base64Of(n)}}
	}
	ten, over := doc(maxRequestFile), doc(maxRequestFile+1)

	var d, loaded requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", ten), http.StatusCreated, &d)
	decode(t, e.call(owner, "PUT", "/api/requests/"+d.ID, ten), http.StatusOK, &loaded)
	if loaded.BodyFile == nil || len(loaded.BodyFile.Data) != len(ten.BodyFile.Data) {
		t.Fatal("the 10 MB file was not stored whole")
	}
	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"draft": ten}), http.StatusOK, &out)
	if out.Result.Status != http.StatusOK || received.Load() != maxRequestFile {
		t.Errorf("send with a 10 MB file: status %d, error %q, %d bytes reached the target", out.Result.Status, out.Result.Error, received.Load())
	}

	for what, rec := range map[string]*httptest.ResponseRecorder{
		"create": e.call(owner, "POST", "/api/requests", over),
		"update": e.call(owner, "PUT", "/api/requests/"+d.ID, over),
		"send":   e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"draft": over}),
	} {
		if rec.Code != http.StatusRequestEntityTooLarge || errorOf(rec) != filesTooBig {
			t.Errorf("%s with 10 MB and one byte: status %d, error %q; want 413", what, rec.Code, errorOf(rec))
		}
	}
}

// Files travel as base64 inside the JSON body, so the body cap must leave
// room for the 10 MB of files the server promises (issue #87).
func TestRequestTakesFilesUpToTenMB(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	var received atomic.Int64 // bytes of the upload that reached the target
	tg := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n, _ := io.Copy(io.Discard, r.Body)
		received.Store(n)
	}))
	t.Cleanup(tg.Close)
	six := requestDoc{Name: "six", Method: "POST", URL: tg.URL + "/upload", BodyMode: "binary",
		BodyFile: &runner.File{Name: "six.bin", Data: strings.Repeat("A", 6<<20*4/3)}}
	var d, loaded requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", six), http.StatusCreated, &d)
	decode(t, e.call(owner, "GET", "/api/requests/"+d.ID, nil), http.StatusOK, &loaded)
	if loaded.BodyFile == nil || len(loaded.BodyFile.Data) != len(six.BodyFile.Data) {
		t.Fatal("the 6 MB file was not stored whole")
	}

	// Exactly 10 MB, split over a form field and the body file.
	half := base64Of(maxRequestFile / 2)
	ten := six
	ten.BodyFile = &runner.File{Name: "half.bin", Data: half}
	ten.FormData = []runner.FormField{{Key: "file", Type: "file", FileName: "half.bin", Value: half, Enabled: true}}
	want(t, e.call(owner, "POST", "/api/requests", ten), http.StatusCreated)
	decode(t, e.call(owner, "PUT", "/api/requests/"+d.ID, ten), http.StatusOK, &loaded)
	if len(loaded.FormData) != 1 || len(loaded.FormData[0].Value) != len(half) || loaded.BodyFile == nil || len(loaded.BodyFile.Data) != len(half) {
		t.Error("the update did not store 10 MB of files whole")
	}

	// The editor sends its unsaved request, files included, as the draft.
	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"draft": six}), http.StatusOK, &out)
	if out.Result.Status != http.StatusOK || received.Load() != 6<<20 {
		t.Errorf("send with a 6 MB file in the draft: status %d, error %q, %d bytes reached the target", out.Result.Status, out.Result.Error, received.Load())
	}
}

// target records what the runner sent.
type target struct {
	*httptest.Server
	mu   sync.Mutex
	urls []string
	auth []string
}

func newTarget(t *testing.T) *target {
	tg := &target{}
	tg.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		tg.mu.Lock()
		tg.urls = append(tg.urls, r.URL.RequestURI())
		tg.auth = append(tg.auth, r.Header.Get("Authorization"))
		tg.mu.Unlock()
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"ok":true}`))
	}))
	t.Cleanup(tg.Close)
	return tg
}

type sendOut struct {
	Result      runner.Result `json:"result"`
	HistoryID   string        `json:"historyId"`
	Environment string        `json:"environment"`
}

func TestSendRequest(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	tg := newTarget(t)

	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "base_url", "value": tg.URL, "enabled": true},
		{"key": "secret_key", "value": "tok-12345678", "kind": "secret", "enabled": true},
	}), http.StatusOK)

	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "List users", "url": "{{base_url}}/v1/users",
		"params": []map[string]any{{"key": "limit", "value": "20", "enabled": true}, {"key": "off", "value": "1", "enabled": false}},
		"auth":   map[string]any{"type": "bearer", "token": "{{secret_key}}"},
	}), http.StatusCreated, &d)

	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK, &out)
	if out.Result.Status != 200 || out.Result.Body != `{"ok":true}` || out.Environment != "Staging" || out.Result.Error != "" {
		t.Fatalf("result: %+v", out)
	}
	if len(tg.urls) != 1 || tg.urls[0] != "/v1/users?limit=20" {
		t.Errorf("the target got %v, want one call to /v1/users?limit=20", tg.urls)
	}
	if tg.auth[0] != "Bearer tok-12345678" {
		t.Errorf("the target got Authorization %q, want the decrypted secret", tg.auth[0])
	}
	// The secret is not shown back, in the answer or in history.
	if raw, _ := json.Marshal(out); strings.Contains(string(raw), "tok-12345678") {
		t.Errorf("the response shows the secret: %s", raw)
	}
	var stored string
	e.scan(&stored, `SELECT req_headers::text || res_body FROM history WHERE id::text = $1 AND workspace_id::text = $2`, out.HistoryID, ws)
	if strings.Contains(stored, "tok-12345678") {
		t.Errorf("history stores the secret: %s", stored)
	}

	// An unsaved draft is what gets sent, and it changes nothing stored.
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{
		"draft": map[string]any{"name": "List users", "method": "GET", "url": tg.URL + "/draft", "auth": map[string]any{"type": "none"}},
	}), http.StatusOK, &out)
	if got := tg.urls[len(tg.urls)-1]; got != "/draft" {
		t.Errorf("the draft was not what was sent: %s", got)
	}
	var again requestDoc
	decode(t, e.call(owner, "GET", "/api/requests/"+d.ID, nil), http.StatusOK, &again)
	if again.URL != "{{base_url}}/v1/users" {
		t.Errorf("sending a draft changed the saved request: %q", again.URL)
	}

	var history []struct{ ID, Method, URL string }
	decode(t, e.call(owner, "GET", "/api/history", nil), http.StatusOK, &history)
	if len(history) != 2 {
		t.Errorf("history has %d entries, want 2", len(history))
	}
}

func TestSendLeavesOutASecretItCannotDecrypt(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	tg := newTarget(t)
	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "api_token", "value": "tok-12345678", "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"url": tg.URL + "/x"}), http.StatusCreated, &d)

	e.bao.DropKey(transitKey(ws)) // OpenBao no longer has the workspace's key
	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK, &out)
	const note = "Couldn't decrypt api_token, so it was left out. OpenBao doesn't have this workspace's key, or the key it has can't read what is stored. Re-enter it in Environments."
	if out.Result.Status != 200 || out.Result.ScriptError != note {
		t.Errorf("status %d, scriptError %q, want %q", out.Result.Status, out.Result.ScriptError, note)
	}
}

// Issue #307: in a workspace created after the server signed in to OpenBao,
// a secret saved and then sent after OpenBao stopped honouring the token
// (it was restarted) is decrypted and used, not a 500.
func TestSendDecryptsASecretInANewWorkspaceAfterTheTokenIsRefused(t *testing.T) {
	e := newEnv(t)
	owner := e.user("olivia")
	e.bao.RevokeTokens()
	ws := e.workspace("Created later")
	e.join(ws, "olivia", "owner")
	tg := newTarget(t)
	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "api_token", "value": "tok-12345678", "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/x", "auth": map[string]any{"type": "bearer", "token": "{{api_token}}"},
	}), http.StatusCreated, &d)

	e.bao.RevokeTokens()
	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK, &out)
	if out.Result.Status != 200 || out.Result.ScriptError != "" {
		t.Fatalf("status %d, scriptError %q", out.Result.Status, out.Result.ScriptError)
	}
	if len(tg.auth) != 1 || tg.auth[0] != "Bearer tok-12345678" {
		t.Errorf("the target got Authorization %v, want the decrypted secret", tg.auth)
	}
	if !e.bao.HasKey(transitKey(ws)) {
		t.Error("no Transit key for the new workspace")
	}
}

// Issue #167: the note names the variables and what to do, and no cause the
// server can't see (it used to blame a dev-mode restart).
func TestUndecryptableNote(t *testing.T) {
	got := undecryptableNote([]string{"api_token", "db_password"})
	const want = "Couldn't decrypt api_token, db_password, so they were left out. OpenBao doesn't have this workspace's key, or the key it has can't read what is stored. Re-enter them in Environments."
	if got != want {
		t.Errorf("got  %q\nwant %q", got, want)
	}
	if strings.Contains(strings.ToLower(got), "dev-mode") || strings.Contains(got, "restart") {
		t.Errorf("the note names a cause the server can't see: %q", got)
	}
}

// Issue #57: a query parameter that is in both the URL and the Params rows
// went out twice. Fixed by pull request #60.
func TestSendQueryParamOnceWhenURLAndParamsBothHaveIt(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	tg := newTarget(t)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"url": tg.URL + "/v1/users?limit=20&role=admin",
		"params": []map[string]any{
			{"key": "limit", "value": "20", "enabled": true},
			{"key": "role", "value": "admin", "enabled": true},
			{"key": "cursor", "value": "{{next_cursor}}", "enabled": false},
		},
	}), http.StatusCreated, &d)
	want(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK)
	if len(tg.urls) != 1 || tg.urls[0] != "/v1/users?limit=20&role=admin" {
		t.Errorf("the target got %v, want /v1/users?limit=20&role=admin once", tg.urls)
	}
}

// A request deleted while its send runs (its collection deleted, say) still
// gets its response; history keeps the entry with request_id NULL (#403).
func TestSendWhoseRequestIsDeletedMidSend(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	var id string
	tg := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// Between load and history save: the request row goes away.
		// Not e.exec: t.Fatal must not run outside the test's goroutine.
		if _, err := e.db.Exec(context.Background(), `DELETE FROM requests WHERE id::text = $1`, id); err != nil {
			t.Errorf("deleting the request mid-send: %v", err)
		}
		_, _ = w.Write([]byte(`{"ok":true}`))
	}))
	t.Cleanup(tg.Close)

	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "Slow", "url": tg.URL + "/slow"}), http.StatusCreated, &d)
	id = d.ID

	var out sendOut
	decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK, &out)
	if out.Result.Status != http.StatusOK || out.Result.Body != `{"ok":true}` || out.Environment != "Staging" {
		t.Fatalf("result: %+v", out)
	}
	if n := e.count(`SELECT count(*) FROM requests WHERE id::text = $1`, d.ID); n != 0 {
		t.Fatal("the request was not deleted during the send")
	}
	if n := e.count(`SELECT count(*) FROM history WHERE id::text = $1 AND workspace_id::text = $2 AND request_id IS NULL`, out.HistoryID, ws); n != 1 {
		t.Errorf("history entry %q with request_id NULL: %d rows, want 1", out.HistoryID, n)
	}
}

func TestIsRequestGoneIsOnlyTheRequestForeignKey(t *testing.T) {
	for _, c := range []struct {
		err  error
		want bool
	}{
		{&pgconn.PgError{Code: "23503", ConstraintName: "history_request_id_fkey"}, true},
		{fmt.Errorf("wrapped: %w", &pgconn.PgError{Code: "23503", ConstraintName: "history_request_id_fkey"}), true},
		{&pgconn.PgError{Code: "23503", ConstraintName: "history_api_id_fkey"}, false},
		{&pgconn.PgError{Code: "23503", ConstraintName: "history_user_id_fkey"}, false},
		{&pgconn.PgError{Code: "23505", ConstraintName: "history_request_id_fkey"}, false},
		{errors.New("connection refused"), false},
		{nil, false},
	} {
		if got := isRequestGone(c.err); got != c.want {
			t.Errorf("isRequestGone(%v) = %v, want %v", c.err, got, c.want)
		}
	}
}
