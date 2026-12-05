package storage

import (
	"bufio"
	"bytes"
	"context"
	"crypto/md5"
	"encoding/hex"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"
)

// fakeS3 is an httptest stand-in for S3-compatible storage (path-style
// addressing): buckets, and objects that can be put, read and deleted. It
// checks that calls are signed, not the signature itself.
type fakeS3 struct {
	endpoint string // host:port, as storage.New takes it

	mu      sync.Mutex
	buckets map[string]map[string]object
	calls   []string // "METHOD /path"
	fail    int      // when set, every call answers with this status
}

type object struct {
	body        []byte
	contentType string
}

func newFakeS3(t *testing.T) *fakeS3 {
	f := &fakeS3{buckets: map[string]map[string]object{}}
	srv := httptest.NewServer(http.HandlerFunc(f.serve))
	t.Cleanup(srv.Close)
	f.endpoint = strings.TrimPrefix(srv.URL, "http://")
	return f
}

func (f *fakeS3) object(bucket, key string) (object, bool) {
	f.mu.Lock()
	defer f.mu.Unlock()
	o, ok := f.buckets[bucket][key]
	return o, ok
}

func s3Error(w http.ResponseWriter, status int, code string) {
	w.Header().Set("Content-Type", "application/xml")
	w.WriteHeader(status)
	fmt.Fprintf(w, `<?xml version="1.0" encoding="UTF-8"?><Error><Code>%s</Code><Message>%s</Message></Error>`, code, code)
}

func (f *fakeS3) serve(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.calls = append(f.calls, r.Method+" "+r.URL.Path)
	if f.fail != 0 {
		s3Error(w, f.fail, "AccessDenied")
		return
	}
	if !strings.HasPrefix(r.Header.Get("Authorization"), "AWS4-HMAC-SHA256 Credential=test-access/") {
		s3Error(w, http.StatusForbidden, "AccessDenied")
		return
	}
	bucket, key, _ := strings.Cut(strings.TrimPrefix(r.URL.Path, "/"), "/")
	objects, exists := f.buckets[bucket]
	if key == "" { // bucket calls
		switch {
		case r.Method == http.MethodPut:
			f.buckets[bucket] = map[string]object{}
		case !exists:
			s3Error(w, http.StatusNotFound, "NoSuchBucket")
		case r.Method == http.MethodGet && r.URL.Query().Has("location"):
			w.Header().Set("Content-Type", "application/xml")
			fmt.Fprint(w, `<?xml version="1.0" encoding="UTF-8"?><LocationConstraint xmlns="http://s3.amazonaws.com/doc/2006-03-01/"></LocationConstraint>`)
		}
		return
	}
	if !exists {
		s3Error(w, http.StatusNotFound, "NoSuchBucket")
		return
	}
	switch r.Method {
	case http.MethodPut:
		body, err := readBody(r)
		if err != nil {
			s3Error(w, http.StatusBadRequest, "IncompleteBody")
			return
		}
		objects[key] = object{body: body, contentType: r.Header.Get("Content-Type")}
		w.Header().Set("ETag", etag(body))
	case http.MethodGet, http.MethodHead:
		o, ok := objects[key]
		if !ok {
			s3Error(w, http.StatusNotFound, "NoSuchKey")
			return
		}
		w.Header().Set("Content-Type", o.contentType)
		w.Header().Set("Content-Length", strconv.Itoa(len(o.body)))
		w.Header().Set("ETag", etag(o.body))
		w.Header().Set("Last-Modified", time.Now().UTC().Format(http.TimeFormat))
		if r.Method == http.MethodGet {
			_, _ = w.Write(o.body)
		}
	case http.MethodDelete:
		delete(objects, key)
		w.WriteHeader(http.StatusNoContent)
	default:
		s3Error(w, http.StatusMethodNotAllowed, "MethodNotAllowed")
	}
}

func etag(b []byte) string { sum := md5.Sum(b); return `"` + hex.EncodeToString(sum[:]) + `"` }

// readBody takes a plain body, or the signed chunks S3 clients send over
// plain HTTP ("aws-chunked": size;chunk-signature=…, data, repeated).
func readBody(r *http.Request) ([]byte, error) {
	if !strings.HasPrefix(r.Header.Get("X-Amz-Content-Sha256"), "STREAMING-") {
		return io.ReadAll(r.Body)
	}
	br := bufio.NewReader(r.Body)
	var out bytes.Buffer
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			return nil, err
		}
		size, err := strconv.ParseInt(strings.SplitN(strings.TrimSpace(line), ";", 2)[0], 16, 64)
		if err != nil {
			return nil, err
		}
		if size == 0 {
			return out.Bytes(), nil // trailers, if any, are not needed here
		}
		if _, err := io.CopyN(&out, br, size); err != nil {
			return nil, err
		}
		if _, err := br.Discard(2); err != nil { // the CRLF after the chunk
			return nil, err
		}
	}
}

func open(t *testing.T, f *fakeS3, bucket string) *S3 {
	t.Helper()
	s, err := New(context.Background(), f.endpoint, "test-access", "test-secret", bucket, false)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return s
}

func TestNewCreatesTheBucketOnce(t *testing.T) {
	f := newFakeS3(t)
	open(t, f, "requara")
	if _, ok := f.buckets["requara"]; !ok {
		t.Fatalf("the bucket was not created; calls: %v", f.calls)
	}
	// A bucket that is already there is left alone, with what is in it.
	f.buckets["requara"]["kept"] = object{body: []byte("x")}
	f.calls = nil
	s := open(t, f, "requara")
	for _, c := range f.calls {
		if strings.HasPrefix(c, "PUT ") {
			t.Errorf("the existing bucket was created again: %v", f.calls)
		}
	}
	if got, err := s.Get(context.Background(), "kept"); err != nil || string(got) != "x" {
		t.Errorf("Get of an object from before: %q, %v", got, err)
	}
}

func TestPutGetDelete(t *testing.T) {
	f := newFakeS3(t)
	s := open(t, f, "requara")
	ctx := context.Background()
	big := bytes.Repeat([]byte("0123456789abcdef"), 20000) // 320 KB: over one signed chunk
	bodies := map[string][]byte{
		"history/7c1f9d0e":  []byte(`{"ok":true,"name":"Zoë ✓"}`),
		"history/empty":     {},
		"history/binary":    {0, 1, 2, 255, 254, '\r', '\n', 0},
		"history/large one": big,
	}
	for key, body := range bodies {
		if err := s.Put(ctx, key, body, "application/octet-stream"); err != nil {
			t.Fatalf("Put %s: %v", key, err)
		}
		stored, ok := f.object("requara", key)
		if !ok || !bytes.Equal(stored.body, body) {
			t.Errorf("%s: the store holds %d bytes, want the %d sent", key, len(stored.body), len(body))
		}
		if stored.contentType != "application/octet-stream" {
			t.Errorf("%s: content type %q", key, stored.contentType)
		}
		got, err := s.Get(ctx, key)
		if err != nil || !bytes.Equal(got, body) {
			t.Errorf("Get %s: %d bytes (err %v), want the %d put", key, len(got), err, len(body))
		}
	}

	// Put again replaces.
	if err := s.Put(ctx, "history/7c1f9d0e", []byte("second"), "text/plain"); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.Get(ctx, "history/7c1f9d0e"); string(got) != "second" {
		t.Errorf("after a second Put: %q", got)
	}

	if err := s.Delete(ctx, "history/7c1f9d0e"); err != nil {
		t.Fatal(err)
	}
	if _, ok := f.object("requara", "history/7c1f9d0e"); ok {
		t.Error("the object is still stored after Delete")
	}
	if _, err := s.Get(ctx, "history/7c1f9d0e"); err == nil {
		t.Error("Get of a deleted object should fail")
	}
	if got, err := s.Get(ctx, "history/binary"); err != nil || !bytes.Equal(got, bodies["history/binary"]) {
		t.Errorf("Delete took another object with it: %v %v", got, err)
	}
	// Deleting what is not there is not an error.
	if err := s.Delete(ctx, "history/never-there"); err != nil {
		t.Errorf("Delete of a missing object: %v", err)
	}
}

func TestGetMissing(t *testing.T) {
	f := newFakeS3(t)
	s := open(t, f, "requara")
	got, err := s.Get(context.Background(), "history/none")
	if err == nil || !strings.Contains(err.Error(), "NoSuchKey") {
		t.Errorf("got %q, err %v; want a NoSuchKey error", got, err)
	}
}

func TestErrors(t *testing.T) {
	f := newFakeS3(t)
	s := open(t, f, "requara")
	ctx := context.Background()

	f.mu.Lock()
	f.fail = http.StatusForbidden
	f.mu.Unlock()
	if err := s.Put(ctx, "k", []byte("v"), "text/plain"); err == nil {
		t.Error("Put: want an error when storage refuses")
	}
	if _, err := s.Get(ctx, "k"); err == nil {
		t.Error("Get: want an error when storage refuses")
	}
	if err := s.Delete(ctx, "k"); err == nil {
		t.Error("Delete: want an error when storage refuses")
	}
	if _, err := New(ctx, f.endpoint, "test-access", "test-secret", "requara", false); err == nil {
		t.Error("New: want an error when storage refuses")
	}

	if _, err := New(ctx, "http://not a host", "a", "b", "requara", false); err == nil {
		t.Error("New: want an error for an endpoint that is not host:port")
	}
	gone, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if _, err := New(gone, "127.0.0.1:1", "a", "b", "requara", false); err == nil {
		t.Error("New: want an error when nothing listens at the endpoint")
	}
}
