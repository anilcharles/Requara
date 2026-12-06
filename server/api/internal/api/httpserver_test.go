package api

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/events"
)

// serve starts the real HTTPServer (the real router and limits) on a test
// listener. adjust may shorten a limit so a test doesn't wait minutes.
func (e *testEnv) serve(adjust func(*http.Server)) *httptest.Server {
	e.t.Helper()
	cfg := e.srv.HTTPServer("")
	if adjust != nil {
		adjust(cfg)
	}
	ts := httptest.NewUnstartedServer(nil)
	ts.Config = cfg
	ts.Start()
	e.t.Cleanup(ts.Close)
	return ts
}

func TestHTTPServerLimits(t *testing.T) {
	cfg := newEnv(t).srv.HTTPServer(":1")
	if cfg.ReadHeaderTimeout <= 0 || cfg.ReadTimeout <= 0 || cfg.IdleTimeout <= 0 {
		t.Errorf("a limit is missing: headers %s, read %s, idle %s", cfg.ReadHeaderTimeout, cfg.ReadTimeout, cfg.IdleTimeout)
	}
	if cfg.WriteTimeout != 0 {
		t.Errorf("WriteTimeout %s would cut long sends and the mock-call stream", cfg.WriteTimeout)
	}
	// 16 MB at 256 kbit/s (32 KB/s). Today's largest bodies are smaller (5 MB
	// of JSON, a 10 MB file on the multipart import); 16 MB is the cap that
	// pull request #111 brings, so the limit must already cover it.
	if need := 16 << 20 / (32 << 10) * time.Second; cfg.ReadTimeout < need {
		t.Errorf("ReadTimeout %s is too short for a 16 MB upload on a slow link (%s)", cfg.ReadTimeout, need)
	}
}

// slowCreate opens a connection and sends the headers of a request create
// that promises length bytes of body; the test feeds the body.
func slowCreate(t *testing.T, ts *httptest.Server, token string, length int) net.Conn {
	t.Helper()
	conn, err := net.Dial("tcp", ts.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	fmt.Fprintf(conn, "POST /api/requests HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer %s\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n", token, length)
	return conn
}

// endedBy reads the server's answer, then waits for the server to close the
// connection; it fails if that takes longer than limit.
func endedBy(t *testing.T, conn net.Conn, limit time.Duration) (status int, body string) {
	t.Helper()
	_ = conn.SetReadDeadline(time.Now().Add(limit))
	br := bufio.NewReader(conn)
	resp, err := http.ReadResponse(br, nil)
	if err != nil {
		t.Fatalf("no answer within %s: %v", limit, err)
	}
	raw, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if _, err := br.ReadByte(); err != io.EOF {
		t.Fatalf("the server kept the connection open (read: %v)", err)
	}
	return resp.StatusCode, string(raw)
}

// tooSlow checks the answer to a body that did not arrive in time: 408, the
// plain message in httpError's shape, and nothing of the network error.
func tooSlow(t *testing.T, status int, body string) {
	t.Helper()
	if status != http.StatusRequestTimeout {
		t.Errorf("status %d, want 408; body: %s", status, body)
	}
	if want := `{"error":"` + bodyTooSlow + `"}`; strings.TrimSpace(body) != want {
		t.Errorf("body %s, want %s", body, want)
	}
	noAddress(t, body)
}

func TestBodyThatStallsIsEndedByTheServer(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	ts := e.serve(func(c *http.Server) { c.ReadTimeout = 300 * time.Millisecond })

	t.Run("stops after a few bytes", func(t *testing.T) {
		conn := slowCreate(t, ts, owner, 1000)
		fmt.Fprint(conn, `{"name":"`) // and then nothing
		status, body := endedBy(t, conn, 5*time.Second)
		tooSlow(t, status, body)
	})
	t.Run("trickles a byte at a time", func(t *testing.T) {
		conn := slowCreate(t, ts, owner, 1000)
		fmt.Fprint(conn, `{"name":"`)
		stop := make(chan struct{})
		defer close(stop)
		go func() {
			for {
				select {
				case <-stop:
					return
				case <-time.After(20 * time.Millisecond):
					if _, err := conn.Write([]byte("a")); err != nil {
						return
					}
				}
			}
		}()
		status, body := endedBy(t, conn, 5*time.Second)
		tooSlow(t, status, body)
	})
	// Refused before the body is read: the server must not wait for the rest.
	t.Run("not signed in", func(t *testing.T) {
		conn := slowCreate(t, ts, "nobody", 1000)
		if status, _ := endedBy(t, conn, 5*time.Second); status != http.StatusUnauthorized {
			t.Errorf("status %d, want 401", status)
		}
	})
	if n := e.count(`SELECT count(*) FROM requests`); n != 0 {
		t.Errorf("%d requests were stored from bodies that never arrived", n)
	}
}

func TestIdleConnectionIsClosed(t *testing.T) {
	e := newEnv(t)
	ts := e.serve(func(c *http.Server) { c.IdleTimeout = 200 * time.Millisecond })

	conn, err := net.Dial("tcp", ts.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	fmt.Fprint(conn, "GET /healthz HTTP/1.1\r\nHost: test\r\n\r\n")
	if status, _ := endedBy(t, conn, 5*time.Second); status != http.StatusOK {
		t.Errorf("status %d, want 200", status)
	}
}

// With the real limits: a JSON body just under the largest size readJSON
// takes is saved, and the same connection then serves the next request.
func TestLargestBodyPasses(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	ts := e.serve(nil)

	create := func(body string) (int, string) {
		t.Helper()
		req, _ := http.NewRequest("POST", ts.URL+"/api/requests", strings.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+owner)
		resp, err := ts.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		raw, _ := io.ReadAll(resp.Body)
		return resp.StatusCode, string(raw)
	}
	const text = 5<<20 - 1<<10 // leaves 1 KB for the JSON around it
	big := `{"name":"big","method":"POST","url":"https://example.test","bodyMode":"raw","body":"` + strings.Repeat("a", text) + `"}`
	if status, body := create(big); status != http.StatusCreated {
		t.Fatalf("status %d, want 201; body: %.200s", status, body)
	}
	if n := e.count(`SELECT count(*) FROM requests WHERE name = 'big' AND length(body) = $1`, text); n != 1 {
		t.Error("the request was not stored whole")
	}
	if status, body := create(`{"name":"next"}`); status != http.StatusCreated {
		t.Fatalf("after the big one: status %d; body: %.200s", status, body)
	}
}

// A slow link: the body arrives in pieces with pauses, inside the limit.
func TestSlowSteadyBodyPasses(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	ts := e.serve(func(c *http.Server) { c.ReadTimeout = 3 * time.Second })

	body := `{"name":"slow","body":"` + strings.Repeat("a", 5000) + `"}`
	conn := slowCreate(t, ts, owner, len(body))
	go func() {
		for len(body) > 0 {
			n := min(len(body), 1000)
			if _, err := conn.Write([]byte(body[:n])); err != nil {
				return
			}
			body = body[n:]
			time.Sleep(100 * time.Millisecond)
		}
	}()
	_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	resp, err := http.ReadResponse(bufio.NewReader(conn), nil)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusCreated {
		t.Errorf("status %d, want 201", resp.StatusCode)
	}
}

// The read limit is on the request only. Once the body has arrived, a send
// may run past it (a slow target, a long timeout), and so may a stream.
func TestLongResponseOutlivesTheReadTimeout(t *testing.T) {
	const limit = 200 * time.Millisecond
	e, ws, owner := oneWorkspace(t)
	ts := e.serve(func(c *http.Server) { c.ReadTimeout = limit })

	slow := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		time.Sleep(4 * limit)
		fmt.Fprint(w, "late but whole")
	}))
	defer slow.Close()

	t.Run("a send to a slow target", func(t *testing.T) {
		var d requestDoc
		decode(t, e.call(owner, "POST", "/api/requests", map[string]any{"name": "Slow", "url": slow.URL}), http.StatusCreated, &d)
		req, _ := http.NewRequest("POST", ts.URL+"/api/requests/"+d.ID+"/send", strings.NewReader(`{}`))
		req.Header.Set("Authorization", "Bearer "+owner)
		resp, err := ts.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		raw, _ := io.ReadAll(resp.Body)
		if resp.StatusCode != http.StatusOK || !strings.Contains(string(raw), "late but whole") {
			t.Errorf("status %d, body %.300s; want the target's answer", resp.StatusCode, raw)
		}
	})
	t.Run("the mock-call stream", func(t *testing.T) {
		req, _ := http.NewRequest("GET", ts.URL+"/api/mocks/stream", nil)
		req.Header.Set("Authorization", "Bearer "+owner)
		resp, err := ts.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("status %d, want 200", resp.StatusCode)
		}
		lines := make(chan string, 8)
		go func() {
			defer close(lines)
			sc := bufio.NewScanner(resp.Body)
			for sc.Scan() {
				lines <- sc.Text()
			}
		}()
		time.Sleep(4 * limit) // well past the read limit
		e.srv.hub.Publish(ws, events.Event{Type: "mock_call", Data: "late"})
		deadline := time.After(5 * time.Second)
		for {
			select {
			case l, ok := <-lines:
				if !ok {
					t.Fatal("the stream was closed before the event arrived")
				}
				if strings.HasPrefix(l, "data: ") {
					return
				}
			case <-deadline:
				t.Fatal("no event on the stream")
			}
		}
	})
}
