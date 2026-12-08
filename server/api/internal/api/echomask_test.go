package api

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// Issue #363: a secret the endpoint echoes back in its response headers or
// body is masked for every client before it is stored: the web send, History
// detail and a collection run.
func TestEchoedSecretIsMaskedForEveryClient(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	const secret = "echo-test-value-123"
	echo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		w.Header().Set("X-Echo", r.Header.Get("Authorization"))
		_, _ = w.Write([]byte(r.Header.Get("X-Key") + " " + string(b)))
	}))
	defer echo.Close()

	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "tok", "value": secret, "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var c struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "Echo"}), http.StatusCreated, &c)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "echo", "method": "POST", "url": echo.URL + "/x", "collectionId": c.ID,
		"headers":  []map[string]any{{"key": "X-Key", "value": "{{tok}}", "enabled": true}},
		"bodyMode": "raw", "body": `{"t":"{{tok}}"}`,
		"auth":       map[string]any{"type": "bearer", "token": "{{tok}}"},
		"postScript": `test("sees the real value", () => expect(res.headers["x-echo"]).toBe("Bearer ` + secret + `"));`,
	}), http.StatusCreated, &d)

	// Web send.
	rec := e.call(owner, "POST", "/api/requests/"+d.ID+"/send", map[string]any{"environmentId": env.ID})
	var out sendOut
	decode(t, rec, http.StatusOK, &out)
	if out.Result.Status != 200 || !strings.Contains(out.Result.Body, "••••••••") {
		t.Fatalf("the echo isn't masked: %+v", out.Result)
	}
	if strings.Contains(rec.Body.String(), secret) {
		t.Errorf("the send answer shows the secret: %s", rec.Body.String())
	}
	// The stored row and History detail.
	var stored string
	e.scan(&stored, `SELECT res_headers::text || res_body FROM history WHERE id::text = $1 AND workspace_id::text = $2`, out.HistoryID, ws)
	if strings.Contains(stored, secret) || !strings.Contains(stored, "••••••••") {
		t.Errorf("history stores: %s", stored)
	}
	if rec := e.call(owner, "GET", "/api/history/"+out.HistoryID, nil); strings.Contains(rec.Body.String(), secret) {
		t.Errorf("History detail shows the secret: %s", rec.Body.String())
	}
	// Collection run: tests still see the real value; nothing stored shows it.
	rec = e.call(owner, "POST", "/api/collections/"+c.ID+"/run", map[string]any{"environmentId": env.ID})
	want(t, rec, http.StatusOK)
	if strings.Contains(rec.Body.String(), secret) || !strings.Contains(rec.Body.String(), `"pass":true`) {
		t.Errorf("collection run: %s", rec.Body.String())
	}
	if n := e.count(`SELECT count(*) FROM history WHERE workspace_id::text = $1 AND (res_body LIKE '%'||$2||'%' OR res_headers::text LIKE '%'||$2||'%')`, ws, secret); n != 0 {
		t.Errorf("%d history rows store the secret", n)
	}
}

// Issue #404: a secret echoed in a Set-Cookie is masked in the Cookies the
// send returns, while the user's cookie jar stores the real value and sends
// it on the next request.
func TestEchoedSecretCookieIsMaskedButTheJarKeepsIt(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	const secret = "cookie-echo-value-123"
	var gotCookie string
	echo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotCookie = r.Header.Get("Cookie")
		if v := r.URL.Query().Get("set"); v != "" {
			http.SetCookie(w, &http.Cookie{Name: "session", Value: v, Path: "/"})
		}
	}))
	defer echo.Close()

	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "tok", "value": secret, "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var set, next requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "set", "method": "GET", "url": echo.URL + "/?set={{tok}}",
	}), http.StatusCreated, &set)
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "next", "method": "GET", "url": echo.URL + "/next",
	}), http.StatusCreated, &next)

	rec := e.call(owner, "POST", "/api/requests/"+set.ID+"/send", map[string]any{"environmentId": env.ID})
	var out sendOut
	decode(t, rec, http.StatusOK, &out)
	if len(out.Result.Cookies) != 1 || out.Result.Cookies[0].Value != "••••••••" {
		t.Fatalf("cookies shown: %+v", out.Result.Cookies)
	}
	if strings.Contains(rec.Body.String(), secret) {
		t.Errorf("the send answer shows the secret: %s", rec.Body.String())
	}
	var stored string
	e.scan(&stored, `SELECT value FROM cookies WHERE workspace_id::text = $1 AND name = 'session'`, ws)
	if stored != secret {
		t.Errorf("the jar stores %q, want the real value", stored)
	}
	want(t, e.call(owner, "POST", "/api/requests/"+next.ID+"/send", map[string]any{"environmentId": env.ID}), http.StatusOK)
	if gotCookie != "session="+secret {
		t.Errorf("next send sent Cookie %q, want the real value", gotCookie)
	}
}
