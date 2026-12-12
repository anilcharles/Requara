package api

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The Rust port (server/api/rust/src/http) is checked against these fixtures
// (#797). They are written from the real Go functions, with no database.
// Regenerate with:
//
//	go test ./internal/api -run TestExportHTTPFixtures -update-http
var updateHTTPFixtures = flag.Bool("update-http", false, "rewrite server/api/rust/fixtures/http")

const httpFixtureDir = "../../rust/fixtures/http"

func contextWithPrincipal(r *http.Request, p *Principal) context.Context {
	return context.WithValue(r.Context(), ctxKey{}, p)
}

func writeHTTPFixture(t *testing.T, name string, v any) {
	t.Helper()
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetIndent("", "  ")
	enc.SetEscapeHTML(false)
	if err := enc.Encode(v); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(httpFixtureDir, name)
	if *updateHTTPFixtures {
		if err := os.MkdirAll(httpFixtureDir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, buf.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	got, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(got, buf.Bytes()) {
		t.Errorf("%s is out of date; run go test ./internal/api -run TestExportHTTPFixtures -update-http", path)
	}
}

type fixtureAnswer struct {
	Status int    `json:"status"`
	Body   string `json:"body"`
}

func TestExportHTTPFixtures(t *testing.T) {
	// keyAllows: the TestKeyAllows cases plus multi-scope keys.
	type keyCase struct {
		Scopes []string `json:"scopes"`
		Method string   `json:"method"`
		Path   string   `json:"path"`
		Want   bool     `json:"want"`
	}
	var keys []keyCase
	scopes := [][]string{{"full access"}, {"collections:read"}, {"collections:write"}, {"runs:write"}, {"history:read"}, {"metrics:read"},
		{"environments:read"}, {"environments:write"}, {"collections:read", "runs:write"}, {}}
	paths := []string{"/api/collections", "/api/collections/1/run", "/api/requests/1/send", "/api/requests/1", "/api/history", "/api/history/1",
		"/api/mocks/calls", "/api/mocks/1", "/api/environments", "/api/environments/1/variables", "/api/me/preferences", "/api/me/keys"}
	for _, sc := range scopes {
		for _, path := range paths {
			for _, m := range []string{"GET", "POST", "PATCH", "DELETE"} {
				r, _ := http.NewRequest(m, path, nil)
				keys = append(keys, keyCase{sc, m, path, keyAllows(sc, r)})
			}
		}
	}
	writeHTTPFixture(t, "key_allows.json", keys)

	// httpError and decodeBody.
	var errs []struct {
		Status int    `json:"status"`
		Msg    string `json:"msg"`
		fixtureAnswer
	}
	for _, c := range []struct {
		status int
		msg    string
	}{{400, "Invalid JSON: x"}, {403, "quote \" and <tag> & \\ \n é"}, {500, ""}, {400, "ctl \x01 \x08 \x0c \xe2\x80\xa8 \xe2\x80\xa9 \x7f"}} {
		w := httptest.NewRecorder()
		httpError(w, c.status, c.msg)
		errs = append(errs, struct {
			Status int    `json:"status"`
			Msg    string `json:"msg"`
			fixtureAnswer
		}{c.status, c.msg, fixtureAnswer{w.Code, w.Body.String()}})
	}
	writeHTTPFixture(t, "http_error.json", errs)

	type bodyCase struct {
		Body   string `json:"body,omitempty"`
		Prefix string `json:"prefix,omitempty"`
		Fill   string `json:"fill,omitempty"`
		Repeat int    `json:"repeat,omitempty"`
		Suffix string `json:"suffix,omitempty"`
		Max    int64  `json:"max"`
		Status int    `json:"status"`
		Msg    string `json:"msg"`
	}
	var bodies []bodyCase
	for _, c := range []struct {
		body string
		max  int64
	}{
		{`{"a":1}`, maxJSONBody}, {"", maxJSONBody}, {"  \n", maxJSONBody}, {`{"a":`, maxJSONBody}, {`{"a":1} garbage`, maxJSONBody},
		{`not json`, maxJSONBody}, {`{"a":"b"`, maxJSONBody}, {`[1,2]`, maxJSONBody}, {`{"a":1}`, 1}, {"", 2 << 20},
		{`{"a":1}`, 3 << 20},
	} {
		bc := bodyCase{Body: c.body, Max: c.max}
		if c.max == 2<<20 {
			// Over the limit: built from parts so the fixture stays small.
			bc = bodyCase{Prefix: `{"a":"`, Fill: "x", Repeat: 3 << 20, Suffix: `"}`, Max: c.max}
			c.body = bc.Prefix + strings.Repeat(bc.Fill, bc.Repeat) + bc.Suffix
		}
		var v map[string]any
		w := httptest.NewRecorder()
		r := httptest.NewRequest("POST", "/", io.NopCloser(strings.NewReader(c.body)))
		bc.Status, bc.Msg = decodeBody(w, r, &v, c.max)
		bodies = append(bodies, bc)
	}
	writeHTTPFixture(t, "decode_body.json", bodies)

	// writeJSON.
	type jsonCase struct {
		Value  any    `json:"value"`
		Status int    `json:"status"`
		Body   string `json:"body"`
	}
	var jsons []jsonCase
	for _, v := range []any{
		map[string]any{"url": "https://x.test/?a=1&b=<2>", "n": 1, "ok": true, "list": []any{"a", nil}},
		map[string]any{"s": "line\nbreak \xe2\x80\xa8 \x01 é"}, []any{}, map[string]any{}, "plain", nil,
	} {
		w := httptest.NewRecorder()
		writeJSON(w, 201, v)
		jsons = append(jsons, jsonCase{v, w.Code, w.Body.String()})
	}
	writeHTTPFixture(t, "write_json.json", jsons)

	// sessionOnly and requireEdit.
	type guardCase struct {
		Guard  string `json:"guard"`
		Role   string `json:"role"`
		Cookie bool   `json:"session"`
		Status int    `json:"status"`
		Body   string `json:"body"`
	}
	var guards []guardCase
	for _, role := range []string{"owner", "editor", "viewer", ""} {
		w := httptest.NewRecorder()
		requireEdit(w, &Principal{MemberRole: role})
		guards = append(guards, guardCase{"requireEdit", role, false, w.Code, w.Body.String()})
	}
	for _, session := range []bool{true, false} {
		p := &Principal{}
		if session {
			p.SessionHash = []byte("h")
		}
		r := httptest.NewRequest("GET", "/", nil)
		r = r.WithContext(contextWithPrincipal(r, p))
		w := httptest.NewRecorder()
		sessionOnly(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.WriteHeader(204) })).ServeHTTP(w, r)
		guards = append(guards, guardCase{"sessionOnly", "", session, w.Code, w.Body.String()})
	}
	writeHTTPFixture(t, "guards.json", guards)

	// mcpAction.
	type actCase struct {
		Method string `json:"method"`
		Path   string `json:"path"`
		UserID string `json:"userId"`
		Action string `json:"action"`
		Target string `json:"targetType"`
		ID     string `json:"id"`
		Call   bool   `json:"call"`
	}
	var acts []actCase
	for _, m := range []string{"POST", "PUT", "PATCH", "DELETE"} {
		for _, path := range []string{"/api/me/preferences", "/api/me/keys/k1", "/api/collections/c1", "/api/collections", "/api/collections/import",
			"/api/members/invite", "/api/members/u1", "/api/members/me", "/api/cookies", "/api/oauth2/token", "/api/requests/r1/send",
			"/api/collections/c1/run", "/api/environments/e1/variables", "/api/requests/r1/examples", "/api/requests/r1/publish",
			"/api/requests/r1/discard", "/api/mocks/m1", "/api/requests/r1/other"} {
			a, tt, id, call := mcpAction(m, path, &Principal{UserID: "me"})
			acts = append(acts, actCase{m, path, "me", a, tt, id, call})
		}
	}
	writeHTTPFixture(t, "mcp_action.json", acts)
}
