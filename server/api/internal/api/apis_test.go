package api

import (
	"bytes"
	"io"
	"mime/multipart"
	"net"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
)

// specOfSize is a valid OpenAPI document of exactly n bytes: a small spec
// padded with one long extension value.
func specOfSize(t *testing.T, n int) []byte {
	t.Helper()
	head := `{"openapi":"3.0.3","info":{"title":"Big API","version":"1.0.0"},` +
		`"paths":{"/pets":{"get":{"responses":{"200":{"description":"ok"}}}}},"x-pad":"`
	tail := `"}`
	pad := n - len(head) - len(tail)
	if pad < 0 {
		t.Fatalf("a spec can't be as small as %d bytes", n)
	}
	return []byte(head + strings.Repeat("a", pad) + tail)
}

// importForm is a multipart form with one part; it returns the body and its
// Content-Type.
func importForm(t *testing.T, field string, file []byte) (*bytes.Buffer, string) {
	t.Helper()
	body := &bytes.Buffer{}
	mw := multipart.NewWriter(body)
	part, err := mw.CreateFormFile(field, "openapi.json")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := part.Write(file); err != nil {
		t.Fatal(err)
	}
	if err := mw.Close(); err != nil {
		t.Fatal(err)
	}
	return body, mw.FormDataContentType()
}

// upload posts a multipart body to the import route.
func (e *testEnv) upload(token string, body io.Reader, contentType string) *httptest.ResponseRecorder {
	e.t.Helper()
	req := httptest.NewRequest("POST", "/api/apis/import", body)
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("Content-Type", contentType)
	rec := httptest.NewRecorder()
	e.h.ServeHTTP(rec, req)
	return rec
}

// countingReader counts what the server takes from a request body.
type countingReader struct {
	r io.Reader
	n int64
}

func (c *countingReader) Read(p []byte) (int, error) {
	n, err := c.r.Read(p)
	c.n += int64(n)
	return n, err
}

func TestImportUploadAtTheLargestSize(t *testing.T) {
	e, _, owner := oneWorkspace(t)

	body, ct := importForm(t, "file", specOfSize(t, maxImportFile))
	var out struct {
		ID, Name   string
		Operations int
	}
	decode(t, e.upload(owner, body, ct), http.StatusCreated, &out)
	if out.ID == "" || out.Name != "Big API" || out.Operations != 1 {
		t.Errorf("import: %+v", out)
	}
	if n := e.count(`SELECT count(*) FROM apis WHERE id::text=$1`, out.ID); n != 1 {
		t.Errorf("%d APIs saved, want 1", n)
	}
}

func TestImportUploadOverTheCap(t *testing.T) {
	e, _, owner := oneWorkspace(t)

	// 64 MB: the form's opening lines, then a file that never seems to end.
	const size = 64 << 20
	form, ct := importForm(t, "file", nil)
	opening := form.Bytes()[:bytes.Index(form.Bytes(), []byte("\r\n\r\n"))+4]
	body := &countingReader{r: io.MultiReader(bytes.NewReader(opening), io.LimitReader(zeros{}, size))}

	rec := e.upload(owner, body, ct)
	want(t, rec, http.StatusRequestEntityTooLarge)
	if got := errorOf(rec); got != "Upload a file up to 10 MB" {
		t.Errorf("error = %q", got)
	}
	// The server stops at the cap; a read may run a little past it.
	if body.n > maxImportBody+1<<20 {
		t.Errorf("the server read %d bytes of the body, want it to stop near %d", body.n, int64(maxImportBody))
	}
	if n := e.count(`SELECT count(*) FROM apis`); n != 0 {
		t.Errorf("%d APIs saved, want none", n)
	}
}

// zeros is an endless run of '0' characters.
type zeros struct{}

func (zeros) Read(p []byte) (int, error) {
	for i := range p {
		p[i] = '0'
	}
	return len(p), nil
}

// A file just over 10 MB fits in the body's cap (which leaves room for the
// form around the file). It's refused, not cut to 10 MB and parsed.
func TestImportUploadFileOverTheLimit(t *testing.T) {
	e, _, owner := oneWorkspace(t)

	body, ct := importForm(t, "file", specOfSize(t, maxImportFile+1))
	rec := e.upload(owner, body, ct)
	want(t, rec, http.StatusRequestEntityTooLarge)
	if got := errorOf(rec); got != "Upload a file up to 10 MB" {
		t.Errorf("error = %q", got)
	}
	if n := e.count(`SELECT count(*) FROM apis`); n != 0 {
		t.Errorf("%d APIs saved, want none", n)
	}
}

func TestImportUploadWithoutAFile(t *testing.T) {
	e, _, owner := oneWorkspace(t)

	body, ct := importForm(t, "other", specOfSize(t, 1024))
	rec := e.upload(owner, body, ct)
	want(t, rec, http.StatusBadRequest)
	if got := errorOf(rec); got != "Choose a file to import" {
		t.Errorf("error = %q", got)
	}
}

// The {"url": "..."} way of importing is as before.
func TestImportFromURL(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	spec := specOfSize(t, 1024)
	origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.Write(spec) }))
	t.Cleanup(origin.Close)

	var out struct {
		ID, Name   string
		Operations int
	}
	decode(t, e.call(owner, "POST", "/api/apis/import", map[string]string{"url": origin.URL}), http.StatusCreated, &out)
	if out.ID == "" || out.Name != "Big API" || out.Operations != 1 {
		t.Errorf("import: %+v", out)
	}

	rec := e.call(owner, "POST", "/api/apis/import", map[string]string{"url": "ftp://example.test/spec"})
	want(t, rec, http.StatusBadRequest)
	if got := errorOf(rec); !strings.HasPrefix(got, "Couldn't read the spec: ") {
		t.Errorf("error = %q", got)
	}
}

// A failed fetch never answers with the target's address or port (#191).
func TestImportFromURLHidesAddresses(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	// A port nothing listens on: the connection is refused.
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	dead := "http://" + ln.Addr().String() + "/spec.yaml"
	port := ln.Addr().(*net.TCPAddr).Port
	ln.Close()

	check := func(name, url, wantMsg string) {
		t.Helper()
		rec := e.call(owner, "POST", "/api/apis/import", map[string]string{"url": url})
		want(t, rec, http.StatusBadRequest)
		got := errorOf(rec)
		if got != "Couldn't read the spec: "+wantMsg {
			t.Errorf("%s: error = %q", name, got)
		}
		for _, leak := range []string{"127.0.0.1", "::1", strconv.Itoa(port)} {
			if strings.Contains(got, leak) {
				t.Errorf("%s: error %q names %q", name, got, leak)
			}
		}
	}
	check("refused", dead, "Connection refused")

	e.srv.runner.AllowPrivateNetwork = false
	check("blocked", "http://localhost:"+strconv.Itoa(port)+"/spec.yaml",
		"Blocked: the host is a private or internal address. Requara only calls public hosts.")
}
