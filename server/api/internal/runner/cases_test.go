package runner

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// The shared request-building cases (testdata/request-cases.json at the repo
// root, issue #180): the web and desktop tests read the same file. Here each
// request is sent to a local server and what arrives is checked.

const caseHost = "http://api.example.test"

type sharedCase struct {
	Name    string   `json:"name"`
	Note    string   `json:"note"`
	Request Spec     `json:"request"`
	Send    *caseOut `json:"send"`
	XFail   []string `json:"xfail"`
}

type caseOut struct {
	URL     string      `json:"url"`
	Headers [][2]string `json:"headers"`
	Absent  []string    `json:"absent"`
}

func loadSharedCases(t *testing.T) []sharedCase {
	t.Helper()
	data, err := os.ReadFile(filepath.Join("..", "..", "..", "..", "testdata", "request-cases.json"))
	if err != nil {
		t.Fatal(err)
	}
	var file struct {
		Cases []sharedCase `json:"cases"`
	}
	if err := json.Unmarshal(data, &file); err != nil {
		t.Fatal(err)
	}
	if len(file.Cases) == 0 {
		t.Fatal("no cases in testdata/request-cases.json")
	}
	return file.Cases
}

// checkSent lists how what was sent differs from the case; none means it matches.
func checkSent(want *caseOut, url string, got http.Header) []string {
	var diffs []string
	if url != want.URL {
		diffs = append(diffs, "url "+url+", want "+want.URL)
	}
	for _, h := range want.Headers {
		if v, ok := got[http.CanonicalHeaderKey(h[0])]; !ok || !slices.Contains(v, h[1]) {
			diffs = append(diffs, "header "+h[0]+": "+strings.Join(v, ", ")+", want "+h[1])
		}
	}
	for _, name := range want.Absent {
		if v, ok := got[http.CanonicalHeaderKey(name)]; ok {
			diffs = append(diffs, "header "+name+" sent ("+strings.Join(v, ", ")+"), want none")
		}
	}
	return diffs
}

func TestSharedRequestCases(t *testing.T) {
	var gotURI string
	var gotHeaders http.Header
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotURI, gotHeaders = r.RequestURI, r.Header.Clone()
	}))
	defer srv.Close()
	for _, c := range loadSharedCases(t) {
		if c.Send == nil {
			continue
		}
		t.Run(c.Name, func(t *testing.T) {
			gotURI, gotHeaders = "", nil
			spec := c.Request
			spec.URL = strings.Replace(spec.URL, caseHost, srv.URL, 1)
			res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), spec, map[string]string{}, nil)
			var diffs []string
			if res.Error != "" {
				diffs = []string{"send failed: " + res.Error}
			} else {
				diffs = checkSent(c.Send, caseHost+gotURI, gotHeaders)
				if reported := strings.Replace(res.URL, srv.URL, caseHost, 1); reported != c.Send.URL {
					diffs = append(diffs, "reported url "+reported+", want "+c.Send.URL)
				}
			}
			xfail := slices.Contains(c.XFail, "go")
			switch {
			case xfail && len(diffs) == 0:
				t.Errorf("%s: marked xfail for go but passes now; remove \"go\" from its xfail", c.Note)
			case !xfail:
				for _, d := range diffs {
					t.Errorf("%s: %s", c.Note, d)
				}
			}
		})
	}
}
