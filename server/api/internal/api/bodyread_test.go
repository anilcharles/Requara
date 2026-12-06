package api

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"regexp"
	"strconv"
	"strings"
	"testing"
	"time"
)

// failingBody gives what arrived, then fails as a connection would.
type failingBody struct {
	sent io.Reader
	err  error
}

func (b *failingBody) Read(p []byte) (int, error) {
	if n, err := b.sent.Read(p); n > 0 || err != io.EOF {
		return n, err
	}
	return 0, b.err
}
func (b *failingBody) Close() error { return nil }

// netErr is a read error as the net package reports it, addresses included.
func netErr(cause error) error {
	return &net.OpError{
		Op: "read", Net: "tcp",
		Source: &net.TCPAddr{IP: net.IPv4(10, 1, 2, 3), Port: 8080},
		Addr:   &net.TCPAddr{IP: net.IPv4(203, 0, 113, 7), Port: 51234},
		Err:    cause,
	}
}

var addressLike = regexp.MustCompile(`\d+\.\d+\.\d+\.\d+|:\d{2,5}\b|\btcp\b|\[[0-9a-f:]+\]`)

// noAddress fails if an answer shows a network address or Go's error text.
func noAddress(t *testing.T, answer string) {
	t.Helper()
	if addressLike.MatchString(answer) || strings.Contains(answer, "i/o timeout") || strings.Contains(answer, "connection reset") {
		t.Errorf("the answer shows the network error: %s", answer)
	}
}

func TestReadJSONAnswers(t *testing.T) {
	read := func(body io.ReadCloser) *httptest.ResponseRecorder {
		req := httptest.NewRequest("POST", "/api/requests", body)
		rec := httptest.NewRecorder()
		var in struct {
			Name string `json:"name"`
			N    int    `json:"n"`
		}
		if readJSON(rec, req, &in) {
			rec.WriteHeader(http.StatusNoContent)
		}
		return rec
	}
	cut := func(sent string, err error) io.ReadCloser {
		return &failingBody{sent: strings.NewReader(sent), err: err}
	}
	whole := func(s string) io.ReadCloser { return io.NopCloser(strings.NewReader(s)) }

	for _, c := range []struct {
		name   string
		body   io.ReadCloser
		status int
		want   string // the whole message, or its start when it ends in "…"
	}{
		{"times out", cut(`{"name":"`, netErr(os.ErrDeadlineExceeded)), http.StatusRequestTimeout, bodyTooSlow},
		{"times out before the first byte", cut("", netErr(os.ErrDeadlineExceeded)), http.StatusRequestTimeout, bodyTooSlow},
		{"connection closes early", cut(`{"name":"`, io.ErrUnexpectedEOF), http.StatusBadRequest, bodyCutShort},
		{"connection is reset", cut(`{"name":"`, netErr(errors.New("connection reset by peer"))), http.StatusBadRequest, bodyCutShort},
		{"any other read error", cut("", fmt.Errorf("read tcp 10.1.2.3:8080->203.0.113.7:51234: something new")), http.StatusBadRequest, bodyCutShort},
		{"ends before the JSON does", whole(`{"name":"a"`), http.StatusBadRequest, "Invalid JSON: the body ends before the JSON does"},
		{"empty", whole(""), http.StatusBadRequest, "Invalid JSON: the body is empty"},
		{"syntax error", whole(`{"name": nope}`), http.StatusBadRequest, "Invalid JSON: invalid character 'o'…"},
		{"wrong type", whole(`{"n":"three"}`), http.StatusBadRequest, "Invalid JSON: json: cannot unmarshal string…"},
		{"whole", whole(`{"name":"a"}`), http.StatusNoContent, ""},
		// The value is complete, so what the connection does next is not an error.
		{"fails after the JSON", cut(`{"name":"a"}`, netErr(os.ErrDeadlineExceeded)), http.StatusNoContent, ""},
	} {
		t.Run(c.name, func(t *testing.T) {
			rec := read(c.body)
			if rec.Code != c.status {
				t.Fatalf("status %d, want %d; body: %s", rec.Code, c.status, rec.Body)
			}
			if c.status == http.StatusNoContent {
				return
			}
			noAddress(t, rec.Body.String())
			got := errorOf(rec)
			if start, ok := strings.CutSuffix(c.want, "…"); ok {
				if !strings.HasPrefix(got, start) {
					t.Errorf("message %q, want it to start with %q", got, start)
				}
			} else if got != c.want {
				t.Errorf("message %q, want %q", got, c.want)
			}
		})
	}
}

// The SCIM routes read their bodies themselves, and answer in SCIM's shape.
func TestSCIMBodyAnswers(t *testing.T) {
	for _, c := range []struct {
		name   string
		body   io.ReadCloser
		status int
		detail string
	}{
		{"times out", &failingBody{sent: strings.NewReader(`{"userName":"`), err: netErr(os.ErrDeadlineExceeded)}, http.StatusRequestTimeout, bodyTooSlow},
		{"connection closes early", &failingBody{sent: strings.NewReader(`{"userName":"`), err: netErr(errors.New("connection reset by peer"))}, http.StatusBadRequest, bodyCutShort},
		{"syntax error", io.NopCloser(strings.NewReader(`{"userName": nope}`)), http.StatusBadRequest, "Invalid JSON: invalid character 'o' in literal null (expecting 'u')"},
		{"too large", io.NopCloser(strings.NewReader(`{"userName":"` + strings.Repeat("a", 1<<20) + `"}`)), http.StatusRequestEntityTooLarge, "The request is too large: it can be up to 1 MB"},
	} {
		t.Run(c.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			if _, ok := readSCIM(rec, httptest.NewRequest("POST", "/scim/v2/Users", c.body)); ok {
				t.Fatal("the body was accepted")
			}
			if rec.Code != c.status {
				t.Fatalf("status %d, want %d; body: %s", rec.Code, c.status, rec.Body)
			}
			noAddress(t, rec.Body.String())
			var got struct{ Status, Detail string }
			if err := json.Unmarshal(rec.Body.Bytes(), &got); err != nil {
				t.Fatal(err)
			}
			if got.Detail != c.detail || got.Status != strconv.Itoa(c.status) {
				t.Errorf("status %q, detail %q; want %d, %q", got.Status, got.Detail, c.status, c.detail)
			}
		})
	}
}

// Over a real connection, with the server's own read limit.
func TestStalledUploadIsAnswered408(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	ts := e.serve(func(c *http.Server) { c.ReadTimeout = 300 * time.Millisecond })

	conn, err := net.Dial("tcp", ts.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	fmt.Fprintf(conn, "POST /api/apis/import HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer %s\r\nContent-Type: multipart/form-data; boundary=xyz\r\nContent-Length: 1000\r\n\r\n", owner)
	fmt.Fprint(conn, "--xyz\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.json\"\r\n\r\n{") // and then nothing
	status, body := endedBy(t, conn, 5*time.Second)
	if status != http.StatusRequestTimeout || !strings.Contains(body, bodyTooSlow) {
		t.Errorf("status %d, body %s; want 408 and %q", status, body, bodyTooSlow)
	}
	noAddress(t, body)
}
