package api

import (
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/config"
)

func TestCLIDownload(t *testing.T) {
	old := Version
	t.Cleanup(func() { Version = old })
	h := (&Server{cfg: &config.Config{}}).Routes()

	do := func(method, path string) *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(method, path, nil))
		return rec
	}
	cases := []struct {
		version, file, want string
		code                int
	}{
		{"0.1.6", "requara-cli-darwin-arm64.tar.gz", releasesURL + "/download/server-v0.1.6/requara-cli-darwin-arm64.tar.gz", 302},
		{"0.1.6", "requara-cli-darwin-amd64.tar.gz", releasesURL + "/download/server-v0.1.6/requara-cli-darwin-amd64.tar.gz", 302},
		{"0.1.6", "requara-cli-linux-amd64.tar.gz", releasesURL + "/download/server-v0.1.6/requara-cli-linux-amd64.tar.gz", 302},
		{"0.1.6", "requara-cli-linux-arm64.tar.gz", releasesURL + "/download/server-v0.1.6/requara-cli-linux-arm64.tar.gz", 302},
		{"0.1.6", "requara-cli-windows-amd64.zip", releasesURL + "/download/server-v0.1.6/requara-cli-windows-amd64.zip", 302},
		{"0.1.6", "requara-cli-checksums.txt", releasesURL + "/download/server-v0.1.6/requara-cli-checksums.txt", 302},
		{"0.2.0-beta.1", "requara-cli-linux-amd64.tar.gz", releasesURL + "/download/server-v0.2.0-beta.1/requara-cli-linux-amd64.tar.gz", 302},
		// A dev build has no release: 404 with a text pointer, no redirect.
		{"dev", "requara-cli-linux-amd64.tar.gz", "", 404},
		// Only the files the release carries; never an open redirect.
		{"0.1.6", "requara-selfhost-0.1.6.tar.gz", "", 404},
		{"0.1.6", "..%2F..%2Fevil", "", 404},
	}
	for _, method := range []string{"GET", "HEAD"} {
		for _, c := range cases {
			Version = c.version
			rec := do(method, "/api/downloads/"+c.file)
			if rec.Code != c.code || rec.Header().Get("Location") != c.want {
				t.Errorf("%s %s %s: %d %q, want %d %q", method, c.version, c.file, rec.Code, rec.Header().Get("Location"), c.code, c.want)
			}
		}
	}

	Version = "dev"
	rec := do("GET", "/api/downloads/requara-cli-linux-amd64.tar.gz")
	if want := "dev build: download requara-cli from " + serverReleasesURL; !strings.Contains(rec.Body.String(), want) {
		t.Errorf("dev build body %q, want it to contain %q", rec.Body.String(), want)
	}
	if ct := rec.Header().Get("Content-Type"); !strings.HasPrefix(ct, "text/plain") {
		t.Errorf("dev build Content-Type %q, want text/plain", ct)
	}
}
