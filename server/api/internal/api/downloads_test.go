package api

import (
	"net/http/httptest"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/config"
)

func TestCLIDownload(t *testing.T) {
	old := Version
	t.Cleanup(func() { Version = old })
	h := (&Server{cfg: &config.Config{}}).Routes()

	get := func(path string) *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest("GET", path, nil))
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
		// A dev build has no release: the list of server releases instead.
		{"dev", "requara-cli-linux-amd64.tar.gz", releasesURL + "?q=server-v&expanded=true", 302},
		// Only the files the release carries; never an open redirect.
		{"0.1.6", "requara-selfhost-0.1.6.tar.gz", "", 404},
		{"0.1.6", "..%2F..%2Fevil", "", 404},
	}
	for _, c := range cases {
		Version = c.version
		rec := get("/api/downloads/" + c.file)
		if rec.Code != c.code || rec.Header().Get("Location") != c.want {
			t.Errorf("%s %s: %d %q, want %d %q", c.version, c.file, rec.Code, rec.Header().Get("Location"), c.code, c.want)
		}
	}
}
