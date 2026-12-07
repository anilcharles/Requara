package api

import (
	"net/http"
	"regexp"

	"github.com/go-chi/chi/v5"
)

// releasesURL is where the server and requara-cli releases are published.
const releasesURL = "https://github.com/anilcharles/Requara/releases"

// cliFiles are the requara-cli files the release workflow attaches to each
// server-vX.Y.Z release (see .github/workflows/release.yml, job server-cli).
var cliFiles = map[string]bool{
	"requara-cli-darwin-arm64.tar.gz": true,
	"requara-cli-darwin-amd64.tar.gz": true,
	"requara-cli-linux-amd64.tar.gz":  true,
	"requara-cli-linux-arm64.tar.gz":  true,
	"requara-cli-windows-amd64.zip":   true,
	"requara-cli-checksums.txt":       true,
}

var releaseVersion = regexp.MustCompile(`^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$`)

// cliDownload redirects to a requara-cli file on the GitHub release of this
// server's own version. GitHub's releases/latest can't be used: it points at
// whichever release is marked Latest, often a desktop one, which has no
// requara-cli files. Linking the server's own version also gives a CLI that
// matches the server. A dev build has no release: it answers 404 with a short
// text pointing at the server releases, never a redirect to an HTML page that
// `curl -fLO` would save as the archive.
func (s *Server) cliDownload(w http.ResponseWriter, r *http.Request) {
	file := chi.URLParam(r, "file")
	if !cliFiles[file] {
		http.NotFound(w, r)
		return
	}
	if !releaseVersion.MatchString(Version) {
		http.Error(w, "dev build: download requara-cli from "+serverReleasesURL, http.StatusNotFound)
		return
	}
	http.Redirect(w, r, releasesURL+"/download/server-v"+Version+"/"+file, http.StatusFound)
}

// serverReleasesURL lists only the server releases, which carry requara-cli.
const serverReleasesURL = releasesURL + "?q=server-v&expanded=true"
