package api

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// Issue #1076: a response that isn't text is shown and kept in History, with
// U+FFFD for each byte that Postgres can't store. The size stays the real one.
func TestSendKeepsABinaryResponse(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	for name, c := range map[string]struct{ body, shown string }{
		"invalid UTF-8": {"\x1f\x8b\xe2\x82 end", "\x1f\ufffd\ufffd\ufffd end"},
		"NUL":           {"a\x00b", "a\ufffdb"},
	} {
		t.Run(name, func(t *testing.T) {
			tg := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				w.Header().Set("X-Latin", "caf\xe9")
				_, _ = w.Write([]byte(c.body))
			}))
			t.Cleanup(tg.Close)
			var d requestDoc
			decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
				"url": tg.URL, "postScript": `pm.test("nul \u0000 name", () => { throw new Error("nul \u0000 error") })`,
			}), http.StatusCreated, &d)
			var sent struct {
				HistoryID string
				Result    struct {
					Status, SizeBytes int
					Body              string
				}
			}
			decode(t, e.call(owner, "POST", "/api/requests/"+d.ID+"/send", nil), http.StatusOK, &sent)
			if r := sent.Result; r.Status != 200 || r.SizeBytes != len(c.body) || r.Body != c.shown {
				t.Errorf("result = %+v, want 200, %d bytes and %q", r, len(c.body), c.shown)
			}
			if n := e.count(`SELECT count(*) FROM history WHERE request_id=$1 AND res_body=$2 AND size_bytes=$3`, d.ID, c.shown, len(c.body)); n != 1 {
				t.Errorf("history rows with the body = %d, want 1", n)
			}
			if n := e.count(`SELECT count(*) FROM history WHERE request_id=$1 AND res_headers::text LIKE '%caf' || chr(65533) || '%' AND tests::text LIKE '%nul ' || chr(65533) || ' name%'`, d.ID); n != 1 {
				t.Errorf("history rows with the header and the test = %d, want 1", n)
			}
		})
	}
}
