package runner

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

// The authorize URLs Go accepts and refuses, and what it writes for each (#858).
// Written by TestAuthorizeURLFixtures with -update.
const authorizeURLsFixturePath = "../../rust/fixtures/runner/authorize-urls.json"

type fxAuthorizeURL struct {
	In  string `json:"in"`
	OK  bool   `json:"ok"`
	Out string `json:"out"`
}

func TestAuthorizeURLFixtures(t *testing.T) {
	inputs := []string{
		"https://auth.example.com/authorize",
		"https://a b.com/x", "https://[::1/x", "https:///x", "https://a.com:99999/x",
		"http://%zz/", "//x.com/a", "mailto:x@y.z", "https://user:pw@h.com/p",
		"HTTPS://H.COM/P?b=1&a=2#frag", "https://h.com/a b", "https://h.com/%41/x",
		"https://h.com:443", "https://h.com/x?y=a+b&z=%20", "https://h.com/x?bad=%zz",
		"http://[::1]:8080/cb", "https://h.com/été", "ftp://h.com/x", "https://h.com/x?",
		"https://:80/x", "https://h.com/x#%zz", "https://h.com/x?k=1;2", "https://h.com/x?prompt=login&scope=old",
		"https://h.com/a(b)*!", "https://h.com/x#a b", "https://h.com/x#(ok)", "https://a b@h.com/x",
		"https://u%zz@h.com/", "https://h.com/\tx", "https://h[1].com/",
		"https://h.com/x#it's here", "https://h.com/x#", "https://bücher.de/auth", "https://%c3%a9.com/x",
		"https://u:p:q@h.com/x", "https://a!b@h.com/", "https://us%65r@h.com/", "https://%41uth.example.com/authorize",
		"https://h.com/x#a\tb", "https://[example]/x", "https://[1.2.3.4]/x",
		"https://h%2e.com/x", "https://[127.0.0.1]/x", "https://[foo]/x", "https://h.com:80:90/x", "https://::1/x",
		"https://café.example/a", "https://a@b@h.com/x", "https://u!x@h.com/", "https://u%41@h.com/", "https://h.com/x#",
	}
	var out []fxAuthorizeURL
	for _, in := range inputs {
		u, err := AuthorizeURL(Auth{AuthURL: in, ClientID: "cid"}, map[string]string{}, "http://127.0.0.1/cb", "st", "")
		out = append(out, fxAuthorizeURL{In: in, OK: err == nil, Out: u})
	}
	got, err := json.MarshalIndent(out, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	got = append(got, '\n')
	if *updateRunnerFixtures {
		if err := os.MkdirAll(filepath.Dir(authorizeURLsFixturePath), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(authorizeURLsFixturePath, got, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(authorizeURLsFixturePath)
	if err != nil || string(want) != string(got) {
		t.Fatalf("%s is out of date: run go test ./internal/runner -run TestAuthorizeURLFixtures -update", authorizeURLsFixturePath)
	}
}
