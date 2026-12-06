package runner

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
)

// The typed URL is trimmed like the desktop's str::trim before it is sent.
func TestSendTrimsURLWhitespace(t *testing.T) {
	var gotQuery string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotQuery = r.URL.RawQuery
	}))
	defer srv.Close()
	off := false
	cases := map[string]string{
		"trailing newline":  srv.URL + "/get?q=1\n",
		"trailing tab":      srv.URL + "/get?q=1\t",
		"trailing space":    srv.URL + "/get?q=1 ",
		"leading space":     " " + srv.URL + "/get?q=1",
		"unicode spaces":    " 　" + srv.URL + "/get?q=1 \r\n",
		"leading, variable": " {{base}}/get?q=1\n",
	}
	for _, settings := range []Settings{{}, {EncodeURL: &off}} {
		for name, u := range cases {
			gotQuery = ""
			r := &Runner{AllowPrivateNetwork: true}
			res := r.Send(context.Background(), Spec{Method: "GET", URL: u, Settings: settings},
				map[string]string{"base": srv.URL}, nil)
			if res.Error != "" {
				t.Fatalf("%s (encode off=%v): %s", name, settings.EncodeURL != nil, res.Error)
			}
			if gotQuery != "q=1" {
				t.Errorf("%s (encode off=%v): query %q, want q=1", name, settings.EncodeURL != nil, gotQuery)
			}
		}
	}
}
