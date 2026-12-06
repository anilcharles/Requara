package db_test

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
)

// fakeS3 keeps uploaded objects (single PUT or multipart) in memory, or
// answers every request with 500.
type fakeS3 struct {
	mu      sync.Mutex
	objects map[string][]byte
	parts   map[string][]byte
	fail    bool
	aborts  int // multipart uploads aborted (DELETE ?uploadId)
}

func (f *fakeS3) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, _ := io.ReadAll(r.Body)
	if f.fail {
		http.Error(w, `<Error><Code>InternalError</Code><Message>disk full</Message></Error>`, 500)
		return
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	q := r.URL.Query()
	w.Header().Set("Content-Type", "application/xml")
	switch {
	case r.Method == http.MethodPost && q.Has("uploads"):
		fmt.Fprintf(w, `<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>b</Bucket><Key>k</Key><UploadId>u1</UploadId></InitiateMultipartUploadResult>`)
	case r.Method == http.MethodPut && q.Has("partNumber"):
		f.parts[r.URL.Path] = append(f.parts[r.URL.Path], body...) // parts arrive in order here
		w.Header().Set("ETag", `"p"`)
	case r.Method == http.MethodPost && q.Has("uploadId"):
		f.objects[r.URL.Path] = f.parts[r.URL.Path]
		delete(f.parts, r.URL.Path)
		fmt.Fprintf(w, `<CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>backups</Bucket><Key>k</Key><ETag>"x"</ETag></CompleteMultipartUploadResult>`)
	case r.Method == http.MethodDelete && q.Has("uploadId"):
		f.aborts++
		delete(f.parts, r.URL.Path)
		w.WriteHeader(http.StatusNoContent)
	case r.Method == http.MethodPut:
		f.objects[r.URL.Path] = body
		w.Header().Set("ETag", `"x"`)
	default:
		http.Error(w, "unexpected "+r.Method+" "+r.URL.String(), 400)
	}
}

// fakeStreamingPgDump writes a pg_dump stand-in that dumps to stdout, or fails.
func fakeStreamingPgDump(t *testing.T, fail bool) string {
	t.Helper()
	script := "#!/bin/sh\n"
	if fail {
		script += "echo 'connection refused' >&2; exit 1\n"
	} else {
		script += "printf 'PGDMP %s\\n' \"$*\" \"pw=$PGPASSWORD\"\n"
	}
	bin := filepath.Join(t.TempDir(), "pg_dump")
	if err := os.WriteFile(bin, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	return bin
}

func s3Backup(t *testing.T, f *fakeS3, failDump bool) db.S3Backup {
	srv := httptest.NewServer(f)
	t.Cleanup(srv.Close)
	b, err := db.NewBackup(db.BackupS3, "", 0, db.S3Settings{
		Endpoint: srv.URL, Region: "us-east-1", Bucket: "backups", Prefix: "/requara/",
		PathStyle: true, AccessKey: "ak", SecretKey: "sk",
	}, db.SFTPSettings{})
	if err != nil {
		t.Fatal(err)
	}
	s := b.(db.S3Backup)
	s.PgDump = fakeStreamingPgDump(t, failDump)
	return s
}

func TestS3BackupStreamsTheDumpToTheBucket(t *testing.T) {
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	f := &fakeS3{objects: map[string][]byte{}, parts: map[string][]byte{}}
	where, err := db.BackupIfOlder(context.Background(), dbURL, s3Backup(t, f, false), time.Date(2026, 12, 6, 10, 0, 0, 0, time.UTC))
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	if !strings.HasPrefix(where, "s3://backups/requara/") || !strings.HasSuffix(where, "_20261206100000.dump") {
		t.Fatalf("where = %q", where)
	}
	key := "/backups/" + strings.TrimPrefix(where, "s3://backups/")
	got, ok := f.objects[key]
	if !ok {
		t.Fatalf("no object %s; have %v", key, f.objects)
	}
	// Over plain http the body arrives in signed chunks around the dump.
	if !strings.Contains(string(got), "PGDMP --format=custom --no-owner --dbname=") {
		t.Errorf("object = %q", got)
	}
	u, _ := url.Parse(dbURL)
	if p, ok := u.User.Password(); ok && p != "" {
		if strings.Contains(string(got), ":"+p+"@") {
			t.Error("the password is on pg_dump's command line")
		}
		if !strings.Contains(string(got), "pw="+p) {
			t.Error("PGPASSWORD not passed to pg_dump")
		}
	}
}

func TestFailedS3BackupStopsMigration(t *testing.T) {
	for name, tc := range map[string]struct {
		failUpload, failDump bool
		want                 string
	}{
		"upload": {failUpload: true, want: "upload backup"},
		"dump":   {failDump: true, want: "connection refused"},
	} {
		t.Run(name, func(t *testing.T) {
			latest, _ := db.LatestVersion()
			dbURL := olderDatabase(t, latest-1)
			f := &fakeS3{objects: map[string][]byte{}, parts: map[string][]byte{}, fail: tc.failUpload}
			pool, err := db.Start(context.Background(), dbURL, s3Backup(t, f, tc.failDump))
			if err == nil {
				pool.Close()
				t.Fatal("Start should fail")
			}
			if !strings.Contains(err.Error(), "not migrating") || !strings.Contains(err.Error(), tc.want) {
				t.Errorf("error = %v", err)
			}
			if v, _ := version(t, dbURL); v != latest-1 {
				t.Errorf("schema was migrated to %d after a failed backup", v)
			}
			if len(f.objects) != 0 {
				t.Errorf("objects left: %v", f.objects)
			}
		})
	}
}

func TestS3BackupNeedsSettings(t *testing.T) {
	_, err := db.NewBackup(db.BackupS3, "", 0, db.S3Settings{}, db.SFTPSettings{})
	if err == nil || !strings.Contains(err.Error(), "REQUARA_BACKUP_S3_BUCKET") || !strings.Contains(err.Error(), "OpenBao") {
		t.Errorf("err = %v", err)
	}
}

// A pg_dump that fails after more than one part (16 MiB) was uploaded must
// abort the multipart upload, leaving no object and no parts behind.
func TestS3BackupAbortsTheUploadWhenPgDumpFailsMidway(t *testing.T) {
	bin := filepath.Join(t.TempDir(), "pg_dump")
	script := "#!/bin/sh\nhead -c 18874368 /dev/zero\necho 'connection lost' >&2; exit 1\n" // 18 MiB
	if err := os.WriteFile(bin, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	f := &fakeS3{objects: map[string][]byte{}, parts: map[string][]byte{}}
	b := s3Backup(t, f, false)
	b.PgDump = bin
	_, _, err := b.Save(context.Background(), "postgres://u:pw@localhost/app", "app", "app_backup_v1_20260101000000")
	if err == nil || !strings.Contains(err.Error(), "connection lost") {
		t.Fatalf("err = %v", err)
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.aborts != 1 {
		t.Errorf("multipart aborts = %d, want 1", f.aborts)
	}
	if len(f.objects) != 0 || len(f.parts) != 0 {
		t.Errorf("left behind: objects %d, uploads with parts %d", len(f.objects), len(f.parts))
	}
}

func TestS3BackupRefusesAnEndpointWithAPath(t *testing.T) {
	for _, ep := range []string{"https://s3.example.com/backups", "http://seaweedfs:8333/a/b", "ftp://host"} {
		_, err := db.NewBackup(db.BackupS3, "", 0, db.S3Settings{Endpoint: ep, Bucket: "b", AccessKey: "a", SecretKey: "s"}, db.SFTPSettings{})
		if err == nil {
			t.Errorf("%s: want an error", ep)
		}
	}
	for _, ep := range []string{"https://s3.example.com", "https://s3.example.com/", "seaweedfs:8333"} {
		if _, err := db.NewBackup(db.BackupS3, "", 0, db.S3Settings{Endpoint: ep, Bucket: "b", AccessKey: "a", SecretKey: "s"}, db.SFTPSettings{}); err != nil {
			t.Errorf("%s: %v", ep, err)
		}
	}
}
