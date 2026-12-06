package main

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"
)

func TestLocalOnly(t *testing.T) {
	for addr, want := range map[string]bool{
		"127.0.0.1:47321": true, "localhost:9000": true, "[::1]:47321": true,
		"0.0.0.0:47321": false, ":47321": false, "192.168.1.10:47321": false, "127.0.0.1.evil.test:80": false, "": false,
	} {
		if got := localOnly(addr); got != want {
			t.Errorf("localOnly(%q) = %v, want %v", addr, got, want)
		}
	}
}

// home points the user's config folder at a temporary one.
func home(t *testing.T) {
	t.Helper()
	dir := t.TempDir()
	t.Setenv("HOME", dir)            // macOS
	t.Setenv("XDG_CONFIG_HOME", dir) // Linux
	t.Setenv("AppData", dir)         // Windows
	if !strings.HasPrefix(tokenFile(), dir) {
		t.Skipf("the token file %s is not under the test's folder; not touching it", tokenFile())
	}
}

func TestLoadToken(t *testing.T) {
	home(t)
	first, err := loadToken(false)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(first, "ska_") || len(first) != 4+48 {
		t.Errorf("token %q, want ska_ and 48 hex characters", first)
	}
	info, err := os.Stat(tokenFile())
	if err != nil {
		t.Fatal(err)
	}
	if info.Mode().Perm() != 0o600 {
		t.Errorf("token file mode %v, want 0600", info.Mode().Perm())
	}
	// The next start reads the same token.
	if again, _ := loadToken(false); again != first {
		t.Errorf("second load = %q, want the stored %q", again, first)
	}
	// -new-token replaces it.
	renewed, err := loadToken(true)
	if err != nil || renewed == first {
		t.Errorf("renewed = %q (err %v), want a different token", renewed, err)
	}
	if again, _ := loadToken(false); again != renewed {
		t.Errorf("after renewing, load = %q, want %q", again, renewed)
	}
	// A file that is too short to be a token is replaced, not used.
	if err := os.WriteFile(tokenFile(), []byte("short\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if got, _ := loadToken(false); got == "short" || !strings.HasPrefix(got, "ska_") {
		t.Errorf("a damaged token file gave %q", got)
	}
}

const pairing = "ska_0123456789abcdef0123456789abcdef0123456789abcdef"

func post(t *testing.T, h http.Handler, token string, in any) (*httptest.ResponseRecorder, sendOut) {
	t.Helper()
	raw, _ := json.Marshal(in)
	req := httptest.NewRequest("POST", "/send", bytes.NewReader(raw))
	req.Header.Set("Origin", "https://requara.test")
	if token != "" {
		req.Header.Set("X-Requara-Agent-Token", token)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	var out sendOut
	_ = json.Unmarshal(rec.Body.Bytes(), &out)
	return rec, out
}

func TestSendThroughTheAgent(t *testing.T) {
	var got *http.Request
	var gotBody string
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		got, gotBody = r, string(b)
		w.Header().Set("X-Reply", "yes")
		w.WriteHeader(http.StatusCreated)
		_, _ = w.Write([]byte(`{"id":1}`))
	}))
	defer target.Close()

	rec, out := post(t, handler(pairing), pairing, sendIn{
		Method: "POST", URL: target.URL + "/v1/things?a=1", Headers: map[string]string{"X-One": "1", "Content-Type": "application/json"},
		Body: base64.StdEncoding.EncodeToString([]byte(`{"name":"x"}`)),
	})
	if rec.Code != http.StatusOK || out.Error != "" {
		t.Fatalf("status %d, error %q", rec.Code, out.Error)
	}
	if got == nil || got.Method != "POST" || got.URL.RequestURI() != "/v1/things?a=1" || got.Header.Get("X-One") != "1" || gotBody != `{"name":"x"}` {
		t.Errorf("the target got %+v body %q", got, gotBody)
	}
	body, _ := base64.StdEncoding.DecodeString(out.Body)
	if out.Status != 201 || out.StatusText != "Created" || string(body) != `{"id":1}` {
		t.Errorf("out: %+v body %q", out, body)
	}
	found := false
	for _, h := range out.Headers {
		found = found || (h[0] == "X-Reply" && h[1] == "yes")
	}
	if !found {
		t.Errorf("response headers %v lack X-Reply", out.Headers)
	}
	if rec.Header().Get("Access-Control-Allow-Origin") != "https://requara.test" {
		t.Errorf("CORS headers: %v", rec.Header())
	}
}

func TestSendNeedsThePairingToken(t *testing.T) {
	called := false
	target := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { called = true }))
	defer target.Close()
	h := handler(pairing)
	for name, token := range map[string]string{"no token": "", "a wrong token": "ska_wrong", "a prefix of it": pairing[:20]} {
		rec, out := post(t, h, token, sendIn{Method: "GET", URL: target.URL})
		if rec.Code != http.StatusUnauthorized || out.Error == "" {
			t.Errorf("%s: status %d error %q, want 401", name, rec.Code, out.Error)
		}
	}
	if called {
		t.Error("an unpaired page made the agent call the target")
	}
}

func TestAgentHTTPSurface(t *testing.T) {
	h := handler(pairing)
	do := func(method, path, body string) *httptest.ResponseRecorder {
		req := httptest.NewRequest(method, path, strings.NewReader(body))
		req.Header.Set("Origin", "https://requara.test")
		req.Header.Set("X-Requara-Agent-Token", pairing)
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		return rec
	}
	health := do("GET", "/health", "")
	if health.Code != 200 || !strings.Contains(health.Body.String(), `"name":"requara-agent"`) {
		t.Errorf("/health: %d %s", health.Code, health.Body.String())
	}
	// The browser's preflight: allowed, with the headers a paired page sends.
	pre := do("OPTIONS", "/send", "")
	if pre.Code != http.StatusNoContent || !strings.Contains(pre.Header().Get("Access-Control-Allow-Headers"), "X-Requara-Agent-Token") ||
		pre.Header().Get("Access-Control-Allow-Private-Network") != "true" {
		t.Errorf("preflight: %d %v", pre.Code, pre.Header())
	}
	if rec := do("GET", "/send", ""); rec.Code != http.StatusMethodNotAllowed {
		t.Errorf("GET /send → %d, want 405", rec.Code)
	}
	if rec := do("POST", "/send", "{not json"); rec.Code != http.StatusBadRequest {
		t.Errorf("bad JSON → %d, want 400", rec.Code)
	}
}

func TestSendOptionsAndErrors(t *testing.T) {
	no := false
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/redirect":
			http.Redirect(w, r, "/landed", http.StatusFound)
		case "/slow":
			time.Sleep(300 * time.Millisecond)
		default:
			_, _ = w.Write([]byte("landed"))
		}
	}))
	defer target.Close()
	secure := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte("tls")) }))
	defer secure.Close()

	if out := send(sendIn{Method: "GET", URL: target.URL + "/redirect"}); out.Status != 200 {
		t.Errorf("redirects are followed by default: status %d %q", out.Status, out.Error)
	}
	if out := send(sendIn{Method: "GET", URL: target.URL + "/redirect", FollowRedirects: &no}); out.Status != 302 {
		t.Errorf("followRedirects false: status %d, want 302", out.Status)
	}
	if out := send(sendIn{Method: "GET", URL: target.URL + "/slow", TimeoutMs: 50}); !strings.HasPrefix(out.Error, "timed out after 50ms") {
		t.Errorf("timeout: %+v", out)
	}
	if out := send(sendIn{Method: "GET", URL: secure.URL}); out.Error == "" || out.Status != 0 {
		t.Errorf("a certificate nobody trusts must fail by default: %+v", out)
	}
	if out := send(sendIn{Method: "GET", URL: secure.URL, VerifyTLS: &no}); out.Status != 200 {
		t.Errorf("verifyTLS false: %+v", out)
	}
	if out := send(sendIn{Method: "GET", URL: target.URL, Body: "%%% not base64"}); out.Error != "body isn't base64" {
		t.Errorf("bad body: %+v", out)
	}
	if out := send(sendIn{Method: "BAD METHOD", URL: target.URL}); out.Error == "" {
		t.Errorf("bad method: %+v", out)
	}
	if out := send(sendIn{Method: "GET", URL: "http://127.0.0.1:1/"}); out.Error == "" || out.Status != 0 {
		t.Errorf("nothing listening: %+v", out)
	}
}

// serve starts the agent's own server (newServer) on a free loopback port,
// after change has adjusted it, and returns its address.
func serve(t *testing.T, change func(*http.Server)) string {
	t.Helper()
	ts := httptest.NewUnstartedServer(nil)
	ts.Config = newServer("", pairing)
	if change != nil {
		change(ts.Config)
	}
	ts.Start()
	t.Cleanup(ts.Close)
	return ts.Listener.Addr().String()
}

// untilClosed reads conn until the agent closes it, and returns what came
// and how long it took. It fails the test if the agent hasn't closed the
// connection after wait.
func untilClosed(t *testing.T, conn net.Conn, wait time.Duration) (string, time.Duration) {
	t.Helper()
	start := time.Now()
	_ = conn.SetReadDeadline(start.Add(wait))
	raw, err := io.ReadAll(conn)
	var ne net.Error
	if errors.As(err, &ne) && ne.Timeout() {
		t.Fatalf("the agent still held the connection after %v (got %q)", wait, raw)
	}
	return string(raw), time.Since(start)
}

func TestServerLimits(t *testing.T) {
	srv := newServer("127.0.0.1:0", pairing)
	if srv.ReadHeaderTimeout != headerTimeout || srv.ReadTimeout != readTimeout || srv.IdleTimeout != idleTimeout {
		t.Errorf("header %v, read %v, idle %v; want %v, %v, %v", srv.ReadHeaderTimeout, srv.ReadTimeout, srv.IdleTimeout, headerTimeout, readTimeout, idleTimeout)
	}
	if headerTimeout <= 0 || readTimeout <= 0 || idleTimeout <= 0 {
		t.Error("every limit must be set")
	}
	// A WriteTimeout would cut a send to a slow target (timeoutMs goes up to five minutes).
	if srv.WriteTimeout != 0 {
		t.Errorf("WriteTimeout = %v, want none", srv.WriteTimeout)
	}
}

func TestStalledBodyIsEnded(t *testing.T) {
	const limit = 300 * time.Millisecond
	addr := serve(t, func(c *http.Server) { c.ReadTimeout = limit })
	conn, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	// The headers promise a large body; only its first bytes ever come.
	fmt.Fprintf(conn, "POST /send HTTP/1.1\r\nHost: %s\r\nContent-Type: application/json\r\nX-Requara-Agent-Token: %s\r\nContent-Length: 1000000\r\n\r\n{\"method\":", addr, pairing)
	got, took := untilClosed(t, conn, 20*limit)
	if took < limit/2 {
		t.Errorf("closed after %v, before the limit of %v", took, limit)
	}
	if !strings.HasPrefix(got, "HTTP/1.1 408") || !strings.HasSuffix(got, "\r\n\r\n"+bodyTooSlow+"\n") {
		t.Errorf("answer %.300q, want a 408 saying %q", got, bodyTooSlow)
	}
	if strings.Contains(got, "127.0.0.1") || strings.Contains(got, "i/o timeout") {
		t.Errorf("the answer shows the network error: %q", got)
	}
}

// A body the connection closes on gets a plain 400; one that arrived and is
// not JSON keeps the decoder's message.
func TestBodyThatDoesNotDecode(t *testing.T) {
	addr := serve(t, nil)
	conn, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	fmt.Fprintf(conn, "POST /send HTTP/1.1\r\nHost: %s\r\nContent-Type: application/json\r\nX-Requara-Agent-Token: %s\r\nContent-Length: 1000\r\n\r\n{\"method\":", addr, pairing)
	_ = conn.(*net.TCPConn).CloseWrite()
	got, _ := untilClosed(t, conn, 5*time.Second)
	if !strings.HasPrefix(got, "HTTP/1.1 400") || !strings.HasSuffix(got, "\r\n\r\n"+bodyCutShort+"\n") {
		t.Errorf("answer %.300q, want a 400 saying %q", got, bodyCutShort)
	}
	if strings.Contains(got, "127.0.0.1") || strings.Contains(got, "EOF") {
		t.Errorf("the answer shows the read error: %q", got)
	}

	req := httptest.NewRequest("POST", "/send", strings.NewReader(`{"method": nope}`))
	req.Header.Set("X-Requara-Agent-Token", pairing)
	rec := httptest.NewRecorder()
	handler(pairing).ServeHTTP(rec, req)
	if rec.Code != http.StatusBadRequest || !strings.HasPrefix(rec.Body.String(), "invalid character") {
		t.Errorf("not JSON: %d %q, want 400 and the decoder's message", rec.Code, rec.Body)
	}
}

func TestIdleConnectionIsClosed(t *testing.T) {
	const limit = 300 * time.Millisecond
	addr := serve(t, func(c *http.Server) { c.IdleTimeout = limit })
	conn, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	fmt.Fprintf(conn, "GET /health HTTP/1.1\r\nHost: %s\r\n\r\n", addr)
	got, took := untilClosed(t, conn, 20*limit)
	if !strings.HasPrefix(got, "HTTP/1.1 200") || !strings.Contains(got, "requara-agent") {
		t.Errorf("answer %.200q, want /health's", got)
	}
	if took < limit/2 {
		t.Errorf("closed after %v, before the limit of %v", took, limit)
	}
}

// A send takes as long as its target, up to the request's timeoutMs: the
// read limit must not end it.
func TestSlowTargetOutlivesTheReadTimeout(t *testing.T) {
	const limit = 200 * time.Millisecond
	addr := serve(t, func(c *http.Server) { c.ReadTimeout = limit })
	slow := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		time.Sleep(4 * limit)
		fmt.Fprint(w, "late but whole")
	}))
	defer slow.Close()

	raw, _ := json.Marshal(sendIn{Method: "GET", URL: slow.URL, TimeoutMs: 10000})
	req, _ := http.NewRequest("POST", "http://"+addr+"/send", bytes.NewReader(raw))
	req.Header.Set("X-Requara-Agent-Token", pairing)
	start := time.Now()
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var out sendOut
	if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
		t.Fatal(err)
	}
	body, _ := base64.StdEncoding.DecodeString(out.Body)
	if resp.StatusCode != http.StatusOK || out.Status != 200 || string(body) != "late but whole" {
		t.Errorf("status %d, out %+v, body %q; want the target's answer", resp.StatusCode, out, body)
	}
	if took := time.Since(start); took < 4*limit {
		t.Errorf("answered after %v, before the target did", took)
	}
}
