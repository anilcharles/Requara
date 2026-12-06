package runner

import "testing"

func TestWithScheme(t *testing.T) {
	cases := map[string]string{
		"api.example.com/users": "https://api.example.com/users",
		"example.com:8443?a=1":  "https://example.com:8443?a=1",
		"localhost:8080/health": "http://localhost:8080/health",
		"LOCALHOST":             "http://LOCALHOST",
		"127.0.0.1:3000":        "http://127.0.0.1:3000",
		"[::1]:8080/x":          "http://[::1]:8080/x",
		"printer.local/status":  "http://printer.local/status",
		"user:pw@localhost/x":   "http://user:pw@localhost/x",
		"notlocal.com":          "https://notlocal.com",
		"http://example.com":    "http://example.com",
		"https://localhost":     "https://localhost",
		"  example.com  ":       "https://example.com",
		"":                      "",
	}
	for in, want := range cases {
		if got := withScheme(in); got != want {
			t.Errorf("withScheme(%q) = %q, want %q", in, got, want)
		}
	}
}
