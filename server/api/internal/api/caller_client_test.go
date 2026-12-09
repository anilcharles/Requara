package api

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// Issue #525: one detector names the client for every audit row, including
// sign-out, which runs outside authenticate and so has no principal.
func TestCallerClient(t *testing.T) {
	hash := []byte("h")
	req := func(headers ...[2]string) *http.Request {
		r := httptest.NewRequest("GET", "/", nil)
		for _, h := range headers {
			r.Header.Set(h[0], h[1])
		}
		return r
	}
	desktop := [2]string{"Authorization", "Bearer " + desktopTokenPrefix + "abc"}
	apiKey := [2]string{"Authorization", "Bearer rk_abc"}
	cookie := [2]string{"Cookie", sessionCookie + "=x"}
	cases := []struct {
		name string
		r    *http.Request
		p    *Principal
		want string
	}{
		{"mcp", req(apiKey), &Principal{Client: "mcp"}, "mcp"},
		{"desktop token (also has a session hash)", req(desktop), &Principal{SessionHash: hash}, "desktop"},
		{"web cookie", req(cookie), &Principal{SessionHash: hash}, "web"},
		{"api key", req(apiKey), &Principal{}, "api"},
		{"signout desktop, no principal", req(desktop), nil, "desktop"},
		{"signout web, no principal", req(cookie), nil, "web"},
	}
	for _, c := range cases {
		if got := callerClient(c.r, c.p); got != c.want {
			t.Errorf("%s: got %q, want %q", c.name, got, c.want)
		}
	}
}
