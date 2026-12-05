package api

// The handler tests run the real router (Server.Routes) against a real,
// throwaway Postgres (see internal/testdb) and an httptest stand-in for
// OpenBao. Nothing here mocks SQL.

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/auth"
	"github.com/anilcharles/requara/server/api/internal/bao"
	"github.com/anilcharles/requara/server/api/internal/config"
	"github.com/anilcharles/requara/server/api/internal/testbao"
	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestMain(m *testing.M) {
	// One log line per request would bury a failure's own output.
	slog.SetDefault(slog.New(slog.NewTextHandler(io.Discard, nil)))
	os.Exit(m.Run())
}

// What the test server is configured with.
const (
	testFrontend = "http://requara.test"
	testOrg      = "Acme Corp"
	// GitHub's address in the tests. Nothing listens there: starting a
	// GitHub sign-in only builds a link to it.
	testGitHub = "https://github.test"
)

// testProviders are the test server's ways to sign in: GitHub and email
// links. Neither makes a network call when the server starts (an OIDC or
// SAML provider would fetch its metadata).
func testProviders() []config.AuthProvider {
	return []config.AuthProvider{
		{
			ID: "github", Type: "github", Name: "GitHub", ClientID: "test-client",
			GitHubURL: testGitHub, GitHubAPI: testGitHub + "/api/v3",
			AccountURL: testGitHub + "/settings/profile",
		},
		{ID: "email", Type: "email", Name: "Email"},
	}
}

type testEnv struct {
	t   *testing.T
	db  *pgxpool.Pool
	bao *testbao.Fake
	srv *Server
	h   http.Handler
}

// newEnv is a server on its own migrated database. It skips the test when no
// test Postgres is configured.
func newEnv(t *testing.T) *testEnv {
	t.Helper()
	pool := testdb.Migrated(t)
	fake := testbao.New(t)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	b, err := bao.New(ctx, fake.URL, testbao.RoleID, testbao.SecretID)
	if err != nil {
		t.Fatal(err)
	}
	cfg := &config.Config{
		// The runner may call the httptest servers on 127.0.0.1.
		AllowPrivateNetwork: true,
		FrontendURL:         testFrontend, OrgName: testOrg, Providers: testProviders(),
	}
	signin, err := auth.New(ctx, cfg.Providers, cfg.FrontendURL, []byte("test-session-key"), StateStore{DB: pool})
	if err != nil {
		t.Fatal(err)
	}
	srv := New(cfg, pool, b, signin, nil, nil)
	return &testEnv{t: t, db: pool, bao: fake, srv: srv, h: srv.Routes()}
}

func (e *testEnv) exec(sql string, args ...any) {
	e.t.Helper()
	if _, err := e.db.Exec(context.Background(), sql, args...); err != nil {
		e.t.Fatalf("%s: %v", sql, err)
	}
}

func (e *testEnv) scan(dest any, sql string, args ...any) {
	e.t.Helper()
	if err := e.db.QueryRow(context.Background(), sql, args...).Scan(dest); err != nil {
		e.t.Fatalf("%s: %v", sql, err)
	}
}

func (e *testEnv) count(sql string, args ...any) int {
	e.t.Helper()
	var n int
	e.scan(&n, sql, args...)
	return n
}

// user makes a person with a signed-in desktop session and returns that
// session's bearer token. The user's id is the name.
func (e *testEnv) user(name string) string {
	e.t.Helper()
	e.exec(`INSERT INTO users (id, username, email, name) VALUES ($1, $1, $1 || '@example.test', $1)`, name)
	return e.session(name)
}

func (e *testEnv) session(userID string) string {
	e.t.Helper()
	token := desktopTokenPrefix + userID + "-" + time.Now().Format("150405.000000000")
	e.exec(`INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, $2, '', now() + interval '1 hour')`, hashToken(token), userID)
	return token
}

func (e *testEnv) workspace(name string) string {
	e.t.Helper()
	var id string
	e.scan(&id, `INSERT INTO workspaces (name, slug) VALUES ($1, lower($1)) RETURNING id::text`, name)
	return id
}

func (e *testEnv) join(ws, userID, role string) {
	e.t.Helper()
	e.exec(`INSERT INTO members (workspace_id, user_id, role) VALUES ($1, $2, $3)`, ws, userID, role)
}

// call sends one request through the router. token is a bearer token ("" =
// not signed in); headers are "Name: value" pairs.
func (e *testEnv) call(token, method, path string, body any, headers ...string) *httptest.ResponseRecorder {
	e.t.Helper()
	var rd io.Reader
	switch b := body.(type) {
	case nil:
	case string:
		rd = strings.NewReader(b)
	default:
		raw, err := json.Marshal(b)
		if err != nil {
			e.t.Fatal(err)
		}
		rd = bytes.NewReader(raw)
	}
	req := httptest.NewRequest(method, path, rd)
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	for _, h := range headers {
		k, v, _ := strings.Cut(h, ": ")
		req.Header.Set(k, v)
	}
	rec := httptest.NewRecorder()
	e.h.ServeHTTP(rec, req)
	return rec
}

// want fails the test unless the response has that status.
func want(t *testing.T, rec *httptest.ResponseRecorder, status int) {
	t.Helper()
	if rec.Code != status {
		t.Fatalf("status %d, want %d; body: %s", rec.Code, status, rec.Body.String())
	}
}

// decode reads a JSON response into v after checking its status.
func decode(t *testing.T, rec *httptest.ResponseRecorder, status int, v any) {
	t.Helper()
	want(t, rec, status)
	// Start from zero, so a variable used twice can't keep an old field.
	reflect.ValueOf(v).Elem().SetZero()
	if err := json.Unmarshal(rec.Body.Bytes(), v); err != nil {
		t.Fatalf("response is not the JSON expected: %v; body: %s", err, rec.Body.String())
	}
}

func errorOf(rec *httptest.ResponseRecorder) string {
	var e struct{ Error string }
	_ = json.Unmarshal(rec.Body.Bytes(), &e)
	return e.Error
}

// same compares two values by their JSON.
func same(t *testing.T, what string, got, want any) {
	t.Helper()
	g, _ := json.Marshal(got)
	w, _ := json.Marshal(want)
	if !bytes.Equal(g, w) {
		t.Errorf("%s:\n got  %s\n want %s", what, g, w)
	}
}

// tree is what GET /api/collections returns.
type tree []struct {
	ID, Kind, Name string
	Folders        []struct {
		Name     string
		Requests []struct{ ID, Name, Method string }
	}
}

func (tr tree) find(id string) (names []string, ok bool) {
	for _, c := range tr {
		if c.ID != id {
			continue
		}
		for _, f := range c.Folders {
			for _, r := range f.Requests {
				names = append(names, r.Name)
			}
		}
		return names, true
	}
	return nil, false
}

// oneWorkspace is the usual start: one workspace and its owner's token.
func oneWorkspace(t *testing.T) (e *testEnv, ws, owner string) {
	e = newEnv(t)
	owner = e.user("olivia")
	ws = e.workspace("Acme")
	e.join(ws, "olivia", "owner")
	return
}
