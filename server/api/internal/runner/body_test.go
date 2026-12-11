package runner

import (
	"net/http"
	"net/url"
	"testing"
	"time"
)

// A deleted cookie's time is the same moment on every machine, so it is written in UTC
// whatever the server's zone is.
func TestResponseCookiesDeleteTimeIsUTC(t *testing.T) {
	local := time.Local
	time.Local = time.FixedZone("UTC+1", 3600)
	t.Cleanup(func() { time.Local = local })

	u, err := url.Parse("https://example.com/")
	if err != nil {
		t.Fatal(err)
	}
	resp := &http.Response{Header: http.Header{"Set-Cookie": {"gone=1; Max-Age=0"}}, Request: &http.Request{URL: u}}
	got := responseCookies(resp)
	if len(got) != 1 || got[0].Expires == nil {
		t.Fatalf("cookies: %+v", got)
	}
	if s := got[0].Expires.Format(time.RFC3339); s != "1970-01-01T00:00:00Z" {
		t.Fatalf("deleted-cookie time %s, want UTC", s)
	}
}
