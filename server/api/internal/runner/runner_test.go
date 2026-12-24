package runner

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"net/url"
	"slices"
	"strings"
	"testing"
)

func TestSendWithVariablesScriptsAndRedaction(t *testing.T) {
	var gotAuth, gotBody, gotQuery string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotAuth = r.Header.Get("Authorization")
		gotQuery = r.URL.RawQuery
		b, _ := io.ReadAll(r.Body)
		gotBody = string(b)
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(201)
		_, _ = w.Write([]byte(`{"id":"ch_9","captured":false}`))
	}))
	defer srv.Close()

	r := &Runner{AllowPrivateNetwork: true}
	vars := map[string]string{"base_url": srv.URL, "secret_key": "test-redact-me-supersecret", "cust": "cus_1"}
	res := r.Send(context.Background(), Spec{
		Method:     "post",
		URL:        "{{base_url}}/v2/charges",
		Params:     []KV{{Key: "expand[]", Value: "customer", Enabled: true}, {Key: "off", Value: "x", Enabled: false}},
		BodyMode:   "json",
		Body:       `{"customer":"{{cust}}"}`,
		Auth:       Auth{Type: "bearer", Token: "{{secret_key}}"},
		PostScript: `test("201", () => expect(res.status).toBe(201)); env.set("charge_id", res.json.id);`,
	}, vars, []string{"test-redact-me-supersecret"})

	if res.Error != "" {
		t.Fatal(res.Error)
	}
	if res.Status != 201 || gotAuth != "Bearer test-redact-me-supersecret" || gotBody != `{"customer":"cus_1"}` {
		t.Fatalf("status=%d auth=%q body=%q", res.Status, gotAuth, gotBody)
	}
	if gotQuery != "expand%5B%5D=customer" {
		t.Fatalf("query=%q", gotQuery)
	}
	if len(res.Tests) != 1 || !res.Tests[0].Pass || res.EnvChanges["charge_id"] != "ch_9" {
		t.Fatalf("tests=%+v env=%+v", res.Tests, res.EnvChanges)
	}
	for _, h := range res.ReqHeaders {
		if strings.Contains(h.Value, "supersecret") {
			t.Fatalf("secret leaked in stored headers: %+v", h)
		}
	}
	if len(res.Timeline) == 0 {
		t.Fatal("no timeline")
	}
}

func TestBlocksPrivateNetwork(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {}))
	defer srv.Close()
	res := (&Runner{AllowPrivateNetwork: false}).Send(context.Background(), Spec{Method: "GET", URL: srv.URL}, map[string]string{}, nil)
	if !strings.Contains(res.Error, "Blocked") {
		t.Fatalf("expected block, got %q", res.Error)
	}
}

// A request that fails early still answers lists, never null: the web app
// reads their lengths.
func TestFailedSendHasEmptyLists(t *testing.T) {
	for _, url := range []string{"api.example.com/x", "{{nope}}/x", "", "http://127.0.0.1:1/x"} {
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{Method: "GET", URL: url}, map[string]string{}, nil)
		b, _ := json.Marshal(res)
		if res.Error == "" || strings.Contains(string(b), "null") {
			t.Errorf("%q: error %q, json %s", url, res.Error, b)
		}
	}
}

// The URL bar and the Params table can both carry the same parameter: a row
// the URL already has (same key and value) is sent once, anything else as
// written.
func TestParamsAlreadyInURLAreSentOnce(t *testing.T) {
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.URL.RawQuery
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	off := false
	noEncode := Settings{EncodeURL: &off}
	for _, c := range []struct {
		name, query string
		params      []KV
		want        string
		settings    Settings
	}{
		{"same key and value in URL and row", "?limit=20&role=admin", []KV{on("limit", "20"), on("role", "admin")}, "limit=20&role=admin", Settings{}},
		{"same after variables", "?limit={{n}}", []KV{on("limit", "20")}, "limit=20", Settings{}},
		{"variable in the row", "?limit=20", []KV{on("{{k}}", "{{n}}")}, "limit=20", Settings{}},
		{"different values", "?tag=a", []KV{on("tag", "b")}, "tag=a&tag=b", Settings{}},
		{"row only", "", []KV{on("limit", "20")}, "limit=20", Settings{}},
		{"URL only", "?limit=20", nil, "limit=20", Settings{}},
		{"disabled row", "?limit=20", []KV{{Key: "limit", Value: "30", Enabled: false}, {Key: "role", Value: "admin", Enabled: false}}, "limit=20", Settings{}},
		{"repeated in the rows only", "", []KV{on("tag", "a"), on("tag", "a")}, "tag=a&tag=a", Settings{}},
		{"repeated in the URL only", "?tag=a&tag=a", nil, "tag=a&tag=a", Settings{}},
		{"one of two rows is in the URL", "?limit=20", []KV{on("limit", "20"), on("page", "2")}, "limit=20&page=2", Settings{}},
		{"percent-encoded in the URL, plain in the row", "?q=a%20b", []KV{on("q", "a b")}, "q=a%20b", Settings{}},
		{"once in the URL, twice in the rows", "?limit=20", []KV{on("limit", "20"), on("limit", "20")}, "limit=20", Settings{}},
		{"URL with a fragment", "?limit=20#top", []KV{on("limit", "20")}, "limit=20", Settings{}},
		{"fragment and a new row", "?limit=20#top", []KV{on("page", "2")}, "limit=20&page=2", Settings{}},
		{"Encode URL off, same key and value", "?limit=20", []KV{on("limit", "20")}, "limit=20", noEncode},
		{"Encode URL off, different values", "?tag=a", []KV{on("tag", "b")}, "tag=a&tag=b", noEncode},
	} {
		got = ""
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
			Spec{Method: "GET", URL: srv.URL + "/v1/users" + c.query, Params: c.params, Settings: c.settings},
			map[string]string{"n": "20", "k": "limit"}, nil)
		if res.Error != "" {
			t.Errorf("%s: %s", c.name, res.Error)
			continue
		}
		if got != c.want {
			t.Errorf("%s: sent %q, want %q", c.name, got, c.want)
		}
		if reported, _, _ := strings.Cut(res.URL, "#"); !strings.HasSuffix(reported, "?"+c.want) {
			t.Errorf("%s: reported URL %q, want query %q", c.name, res.URL, c.want)
		}
	}
}

// The query typed in the URL goes out as typed: nothing dropped, sorted or
// re-encoded. Params rows follow it; a query API key or JWT replaces its own
// key only.
func TestQueryIsSentAsTyped(t *testing.T) {
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.URL.RawQuery
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	key := func(k, v string) Auth { return Auth{Type: "apikey", In: "query", Key: k, Value: v} }
	for _, c := range []struct {
		name, query string
		params      []KV
		auth        Auth
		want        string
	}{
		{"invalid percent-encoding", "?a=%zz&b=1", nil, Auth{}, "a=%zz&b=1"},
		{"semicolon", "?a=1;b=2&c=3", nil, Auth{}, "a=1;b=2&c=3"},
		{"order", "?b=2&a=1", nil, Auth{}, "b=2&a=1"},
		{"encoding", "?q=a%20b", nil, Auth{}, "q=a%20b"},
		{"no value", "?flag", nil, Auth{}, "flag"},
		{"plus, slash and colon", "?q=a+b&next=/x:y&e=%2f", nil, Auth{}, "q=a+b&next=/x:y&e=%2f"},
		{"empty pairs", "?a=1&&b=2&", nil, Auth{}, "a=1&&b=2&"},
		{"variables", "?z={{n}}&{{k}}=1", nil, Auth{}, "z=20&limit=1"},
		{"a space and non-ASCII can't be sent as they are", "?q=a b&c=é", nil, Auth{}, "q=a%20b&c=%C3%A9"},
		{"a quote, angle brackets and an apostrophe are encoded, like the desktop app does", "?q=\"<>'", nil, Auth{}, "q=%22%3C%3E%27"},
		{"rows follow, encoded, in row order", "?b=2&a=%zz", []KV{on("z", "x y"), on("c", "1&2")}, Auth{}, "b=2&a=%zz&z=x+y&c=1%262"},
		{"row the URL carries is sent once", "?b=2&flag&a=1", []KV{on("a", "1"), on("flag", ""), on("b", "3")}, Auth{}, "b=2&flag&a=1&b=3"},
		{"row after a trailing &", "?a=1&", []KV{on("b", "2")}, Auth{}, "a=1&b=2"},
		{"API key is added last", "?b=2&a=%zz&flag", nil, key("api_key", "s 1"), "b=2&a=%zz&flag&api_key=s+1"},
		{"API key replaces its key in place", "?b=2&api_key=old&a=%zz&api_key=older", nil, key("api_key", "new"), "b=2&api_key=new&a=%zz"},
		{"API key after rows", "?b=2;c&a=1", []KV{on("z", "9")}, key("{{k}}", "{{n}}"), "b=2;c&a=1&z=9&limit=20"},
		{"API key replaces a row", "?b=2", []KV{on("api_key", "old")}, key("api_key", "new"), "b=2&api_key=new"},
	} {
		got = ""
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
			Spec{Method: "GET", URL: srv.URL + "/v1/users" + c.query, Params: c.params, Auth: c.auth},
			map[string]string{"n": "20", "k": "limit"}, nil)
		if res.Error != "" {
			t.Errorf("%s: %s", c.name, res.Error)
			continue
		}
		if got != c.want {
			t.Errorf("%s: sent %q, want %q", c.name, got, c.want)
		}
		if !strings.HasSuffix(res.URL, "?"+c.want) {
			t.Errorf("%s: reported URL %q, want query %q", c.name, res.URL, c.want)
		}
	}

	// A JWT in the query: its own key is replaced, the rest stays.
	got = ""
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
		Spec{Method: "GET", URL: srv.URL + "/v1/users?b=2&token=old&a=%zz", Auth: Auth{Type: "jwt", In: "query", Key: "token", Secret: "s3cret-key", Payload: `{"sub":"1"}`}},
		map[string]string{}, nil)
	if res.Error != "" {
		t.Fatal(res.Error)
	}
	parts := strings.Split(got, "&")
	if len(parts) != 3 || parts[0] != "b=2" || parts[2] != "a=%zz" || !strings.HasPrefix(parts[1], "token=ey") {
		t.Errorf("JWT: sent %q", got)
	}
}

// With AWS Signature auth, the query the server receives is the one that was
// signed: every pair on the wire is in the canonical query, with Encode URL on
// and off. The server works the signature out again from what it received.
func TestAWSSignatureCoversTheQueryThatIsSent(t *testing.T) {
	const secret = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY"
	var got, sig, want string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.URL.RawQuery
		var signed string
		signed, sig = signedWith(r.Header.Get("Authorization"))
		want = func(canonical string) string {
			return awsSignature(r.Method, r.URL.EscapedPath(), canonical, r.Header, r.Host, signed, secret, "eu-west-1", "execute-api")
		}(r.Header.Get("X-Test-Canonical"))
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	off := false
	for _, c := range []struct {
		name, query string
		params      []KV
		settings    Settings
		sent        string // the query on the wire
		canonical   string // what SigV4 signs for it, written out by hand
	}{
		{"invalid percent-encoding", "?a=%zz&b=1", nil, Settings{}, "a=%zz&b=1", "a=%25zz&b=1"},
		{"semicolon", "?a=1;c=2&b=1", nil, Settings{}, "a=1;c=2&b=1", "a=1%3Bc%3D2&b=1"},
		{"repeated keys", "?b=2&a=1&b=1", nil, Settings{}, "b=2&a=1&b=1", "a=1&b=1&b=2"},
		{"valueless key and an empty pair", "?flag&&a=1", nil, Settings{}, "flag&&a=1", "a=1&flag="},
		{"a space is sent encoded and signed once", "?q=a b&p=a+b", nil, Settings{}, "q=a%20b&p=a+b", "p=a%20b&q=a%20b"},
		{"a tab and quotes are sent encoded and signed once", "?q=a\tb&p=\"<>'", nil, Settings{}, "q=a%09b&p=%22%3C%3E%27", "p=%22%3C%3E%27&q=a%09b"},
		{"rows are signed too", "?b=2&a=%zz", []KV{on("z", "x y"), on("c", "1;2")}, Settings{}, "b=2&a=%zz&z=x+y&c=1%3B2", "a=%25zz&b=2&c=1%3B2&z=x%20y"},
		{"Encode URL off: invalid percent-encoding", "?a=%zz&b=1", nil, Settings{EncodeURL: &off}, "a=%zz&b=1", "a=%25zz&b=1"},
		{"Encode URL off: semicolon, flag, empty pair", "?b=2&c=1;d&flag&&e=+", nil, Settings{EncodeURL: &off}, "b=2&c=1;d&flag&&e=+", "b=2&c=1%3Bd&e=%20&flag="},
		{"Encode URL off: rows as written", "?b=2", []KV{on("q", "a%20b"), on("d", "x&y=%zz")}, Settings{EncodeURL: &off}, "b=2&q=a%20b&d=x&y=%zz", "b=2&d=x&q=a%20b&y=%25zz"},
	} {
		got, sig, want = "", "", ""
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{
			Method: "GET", URL: srv.URL + "/v1/users" + c.query, Params: c.params, Settings: c.settings,
			Headers: []KV{on("X-Test-Canonical", c.canonical)},
			Auth:    Auth{Type: "awsv4", AccessKey: "AKIDEXAMPLE", SecretKey: secret, Region: "eu-west-1", Service: "execute-api"},
		}, map[string]string{}, nil)
		if res.Error != "" {
			t.Errorf("%s: %s", c.name, res.Error)
			continue
		}
		if got != c.sent {
			t.Errorf("%s: sent %q, want %q", c.name, got, c.sent)
		}
		if sig == "" || sig != want {
			t.Errorf("%s: signature %q doesn't cover the sent query %q (canonical %q gives %q)", c.name, sig, got, c.canonical, want)
		}
	}
}

// With Encode URL off nothing is encoded, decoded, sorted or dropped: the typed
// query, the Params rows and a query API key or JWT go out as written, and
// keys and values are compared as written. The cases are the desktop app's
// (desktop/src/local.rs), which must send the same.
func TestEncodeURLOffSendsTheQueryAsWritten(t *testing.T) {
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.URL.RawQuery
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	key := func(k, v string) Auth { return Auth{Type: "apikey", In: "query", Key: k, Value: v} }
	off := false
	for _, c := range []struct {
		name, query string
		params      []KV
		auth        Auth
		want        string
	}{
		{"encoded values kept", "?q=a%20b&x=1%262", nil, Auth{}, "q=a%20b&x=1%262"},
		{"order, invalid encoding, semicolon, flag, empty pairs", "?b=2&a=%zz&c=1;d&flag&&e=+", nil, Auth{}, "b=2&a=%zz&c=1;d&flag&&e=+"},
		{"variables", "?z={{n}}&{{k}}=%2F", nil, Auth{}, "z=20&limit=%2F"},
		{"rows follow as written, in row order", "?b=2", []KV{on("q", "a%20b"), on("c", "1+2"), on("d", "x&y=z")}, Auth{}, "b=2&q=a%20b&c=1+2&d=x&y=z"},
		{"a row the URL carries, as written, is sent once", "?q=a%20b&flag&a=1", []KV{on("q", "a%20b"), on("flag", ""), on("a", "2")}, Auth{}, "q=a%20b&flag&a=1&a=2"},
		{"rows are compared as written, not decoded", "?q=a%20b", []KV{on("q", "a+b")}, Auth{}, "q=a%20b&q=a+b"},
		{"disabled and keyless rows are left out", "", []KV{{Key: "off", Value: "x"}, on("", "y"), on("a", "1")}, Auth{}, "a=1"},
		{"row after a trailing &", "?a=1&", []KV{on("b", "2")}, Auth{}, "a=1&b=2"},
		{"API key is added last, as written", "?q=a%20b", []KV{on("z", "%2F")}, key("api_key", "s%201"), "q=a%20b&z=%2F&api_key=s%201"},
		{"API key replaces its key in place, the rest untouched", "?q=a%20b&api_key=old&x=1%262&api_key=older", []KV{on("api_key", "row")}, key("api_key", "new"), "q=a%20b&api_key=new&x=1%262"},
		{"API key is matched by its written key", "?api%5Fkey=old", nil, key("api_key", "new"), "api%5Fkey=old&api_key=new"},
	} {
		got = ""
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
			Spec{Method: "GET", URL: srv.URL + "/v1/users" + c.query, Params: c.params, Auth: c.auth, Settings: Settings{EncodeURL: &off}},
			map[string]string{"n": "20", "k": "limit"}, nil)
		if res.Error != "" {
			t.Errorf("%s: %s", c.name, res.Error)
			continue
		}
		if got != c.want {
			t.Errorf("%s: sent %q, want %q", c.name, got, c.want)
		}
		if !strings.HasSuffix(res.URL, "?"+c.want) {
			t.Errorf("%s: reported URL %q, want query %q", c.name, res.URL, c.want)
		}
	}

	// A JWT in the query: its own key is replaced, the rest stays as written.
	got = ""
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
		Spec{Method: "GET", URL: srv.URL + "/v1/users?q=a%20b&token=old&x=1%262", Settings: Settings{EncodeURL: &off},
			Auth: Auth{Type: "jwt", In: "query", Key: "token", Secret: "s3cret-key", Payload: `{"sub":"1"}`}},
		map[string]string{}, nil)
	if res.Error != "" {
		t.Fatal(res.Error)
	}
	parts := strings.Split(got, "&")
	if len(parts) != 3 || parts[0] != "q=a%20b" || parts[2] != "x=1%262" || !strings.HasPrefix(parts[1], "token=ey") {
		t.Errorf("JWT: sent %q", got)
	}
}

// With Encode URL off, a URL that can't be sent as written is an error that
// names the character and the setting; nothing malformed goes out.
func TestEncodeURLOffRefusesWhatCannotBeSentAsWritten(t *testing.T) {
	sent := 0
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sent++
		got = r.URL.RawQuery
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	off := false
	for _, c := range []struct {
		name, rest string
		params     []KV
		auth       Auth
		want       []string
	}{
		{"space in the query", "/s?q=a b", nil, Auth{}, []string{"a space", "(%20)"}},
		{"space in the path", "/a b", nil, Auth{}, []string{"a space"}},
		{"space in a row", "/s", []KV{on("q", "a b")}, Auth{}, []string{"a space"}},
		{"space from a variable", "/s?q={{v}}", nil, Auth{}, []string{"a space"}},
		{"non-ASCII in a row", "/s", []KV{on("q", "café")}, Auth{}, []string{"the character é", "(%C3%A9)"}},
		{"non-ASCII in the path", "/café", nil, Auth{}, []string{"the character é"}},
		{"tab in the query", "/s?q=a\tb", nil, Auth{}, []string{`a control character (\t)`, "(%09)"}},
		{"newline in the path", "/s\nx", nil, Auth{}, []string{"a control character"}},
		{"# from a row", "/s", []KV{on("q", "a#b")}, Auth{}, []string{"the character #", "(%23)"}},
		{"quote in the query", "/s?q=\"a\"", nil, Auth{}, []string{`the character " in it`, "(%22)"}},
		{"angle bracket in a row", "/s", []KV{on("q", "<a>")}, Auth{}, []string{"the character <"}},
		{"apostrophe in the query", "/s?q='a'", nil, Auth{}, []string{"the character '", "(%27)"}},
		{"space in the API key's name", "/s", nil, Auth{Type: "apikey", In: "query", Key: "api key", Value: "x"}, []string{"a space"}},
		{"space in the JWT's key", "/s", nil, Auth{Type: "jwt", In: "query", Key: "to ken", Secret: "s3cret-key", Payload: `{"sub":"1"}`}, []string{"a space"}},
	} {
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
			Spec{Method: "GET", URL: srv.URL + c.rest, Params: c.params, Auth: c.auth, Settings: Settings{EncodeURL: &off}},
			map[string]string{"v": "a b"}, nil)
		for _, want := range append(c.want, `"Encode URL automatically" is off`, "turn the setting on") {
			if !strings.Contains(res.Error, want) {
				t.Errorf("%s: error %q, want it to say %q", c.name, res.Error, want)
			}
		}
		if res.Status != 0 || res.ReqHeaders == nil {
			t.Errorf("%s: status %d, headers %v", c.name, res.Status, res.ReqHeaders)
		}
		if strings.Contains(res.URL, "=ey") {
			t.Errorf("%s: the reported URL shows the token: %q", c.name, res.URL)
		}
	}
	if sent != 0 {
		t.Errorf("%d requests went out, want none", sent)
	}

	// A # typed in the URL starts the fragment, as always; it isn't an error.
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
		Spec{Method: "GET", URL: srv.URL + "/s?q=a%20b#top one", Settings: Settings{EncodeURL: &off}}, map[string]string{}, nil)
	if res.Error != "" || got != "q=a%20b" {
		t.Errorf("fragment: error %q, sent %q", res.Error, got)
	}
	// The same request goes out once the setting is back on.
	res = (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
		Spec{Method: "GET", URL: srv.URL + "/s?q=a b", Params: []KV{on("r", "c d")}}, map[string]string{}, nil)
	if res.Error != "" || got != "q=a%20b&r=c+d" {
		t.Errorf("setting on: error %q, sent %q", res.Error, got)
	}
}

// With Encode URL on, a typed query's " < > ' and control characters (a tab, a
// newline) go out percent-encoded, like the desktop app sends them, and the
// rest of the query stays byte for byte. Checked on the request line the
// server received. A control character in the host is still an error.
func TestEncodeURLOnEncodesQuotesAndControlCharacters(t *testing.T) {
	sent := 0
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sent++
		got = r.RequestURI
	}))
	defer srv.Close()
	on := func(k, v string) KV { return KV{Key: k, Value: v, Enabled: true} }
	for _, c := range []struct {
		name, rest string
		params     []KV
		auth       Auth
		want       string
	}{
		{"double quote", "/s?q=\"a\"&b=%zz", nil, Auth{}, "/s?q=%22a%22&b=%zz"},
		{"less than", "/s?q=a<b;c", nil, Auth{}, "/s?q=a%3Cb;c"},
		{"greater than", "/s?q=a>b&&", nil, Auth{}, "/s?q=a%3Eb&&"},
		{"apostrophe", "/s?q='a'&e=%2f", nil, Auth{}, "/s?q=%27a%27&e=%2f"},
		{"tab", "/s?q=a\tb&c=+", nil, Auth{}, "/s?q=a%09b&c=+"},
		{"tab in a key", "/s?a\tb=1", nil, Auth{}, "/s?a%09b=1"},
		{"newline and carriage return", "/s?q=a\r\nb", nil, Auth{}, "/s?q=a%0D%0Ab"},
		{"other control characters", "/s?q=a\x01b\x1fc\x7fd", nil, Auth{}, "/s?q=a%01b%1Fc%7Fd"},
		{"tab from a variable", "/s?q={{tab}}", nil, Auth{}, "/s?q=x%09y"},
		{"tab, then a fragment", "/s?q=a\tb#top", nil, Auth{}, "/s?q=a%09b"},
		{"tab in the path", "/a\tb", nil, Auth{}, "/a%09b"},
		{"control characters in the path", "/a\x01b\x7f/c?q=1", nil, Auth{}, "/a%01b%7F/c?q=1"},
		{"tab in the fragment", "/s?q=1#a\tb", nil, Auth{}, "/s?q=1"},
		{"tab in a fragment with no query", "/s#a\tb", nil, Auth{}, "/s"},
		{"a row the tabbed query carries is sent once", "/s?q=a\tb", []KV{on("q", "a\tb"), on("r", "c\td")}, Auth{}, "/s?q=a%09b&r=c%09d"},
		{"API key replaces its key next to a tab", "/s?k=old&q=a\tb", nil, Auth{Type: "apikey", In: "query", Key: "k", Value: "new"}, "/s?k=new&q=a%09b"},
	} {
		got = ""
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(),
			Spec{Method: "GET", URL: srv.URL + c.rest, Params: c.params, Auth: c.auth},
			map[string]string{"tab": "x\ty"}, nil)
		if res.Error != "" {
			t.Errorf("%s: %s", c.name, res.Error)
			continue
		}
		if got != c.want {
			t.Errorf("%s: request line has %q, want %q", c.name, got, c.want)
		}
		if !strings.Contains(res.URL, c.want) {
			t.Errorf("%s: reported URL %q, want it to hold %q", c.name, res.URL, c.want)
		}
	}

	// In the scheme or the host a control character is still an error.
	sent = 0
	host := strings.TrimPrefix(srv.URL, "http://")
	for _, u := range []string{"http://\t" + host + "/s?q=1", "http://" + host[:3] + "\t" + host[3:] + "/s?q=1", "ht\ttp://" + host + "/s?q=1", "http://" + host + "\x01/s"} {
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{Method: "GET", URL: u}, map[string]string{}, nil)
		if !strings.Contains(res.Error, "Invalid URL") {
			t.Errorf("%q: error %q, want Invalid URL", u, res.Error)
		}
	}
	if sent != 0 {
		t.Errorf("%d requests went out for an invalid URL, want none", sent)
	}
}

func TestSendMasksSecretsEchoedInTheResponse(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Echo", r.Header.Get("X-Key"))
		_, _ = w.Write([]byte(`{"key":"` + r.Header.Get("X-Key") + `"}`))
	}))
	defer srv.Close()
	const sec = "echo-me-supersecret"
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{
		Method:     "get",
		URL:        srv.URL,
		Headers:    []KV{{Key: "X-Key", Value: "{{k}}", Enabled: true}},
		PostScript: `test("real body", () => expect(res.json.key).toBe("` + sec + `")); console.log(res.json.key);`,
	}, map[string]string{"k": sec}, []string{sec})
	if res.Error != "" || len(res.Tests) != 1 || !res.Tests[0].Pass {
		t.Fatalf("err=%q tests=%+v", res.Error, res.Tests)
	}
	b, _ := json.Marshal(res)
	if strings.Contains(string(b), sec) {
		t.Fatalf("secret echoed in result: %s", b)
	}
	if !strings.Contains(res.Body, "••••••••") {
		t.Fatalf("body not masked: %q", res.Body)
	}
}

// Issue #404: a secret echoed in a Set-Cookie is masked in the Cookies list
// shown to the user, as in the Headers; JarCookies keeps the real value, so
// the jar sends it again.
func TestSendMasksSecretsEchoedInCookies(t *testing.T) {
	const sec = "cookie-secret-value-1"
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if v := r.URL.Query().Get("set"); v != "" {
			http.SetCookie(w, &http.Cookie{Name: "session", Value: v, Path: "/"})
		}
		_, _ = w.Write([]byte(r.Header.Get("Cookie")))
	}))
	defer srv.Close()
	run := &Runner{AllowPrivateNetwork: true}
	res := run.Send(context.Background(), Spec{
		Method:     "GET",
		URL:        srv.URL + "/?set={{k}}",
		PostScript: `test("real cookie", () => expect(res.headers["set-cookie"]).toContain("` + sec + `"));`,
	}, map[string]string{"k": sec}, []string{sec})
	if res.Error != "" || len(res.Tests) != 1 || !res.Tests[0].Pass {
		t.Fatalf("err=%q tests=%+v", res.Error, res.Tests)
	}
	if len(res.Cookies) != 1 || res.Cookies[0].Value != "••••••••" {
		t.Fatalf("cookies shown: %+v", res.Cookies)
	}
	if b, _ := json.Marshal(res); strings.Contains(string(b), sec) {
		t.Fatalf("secret in result: %s", b)
	}
	if len(res.JarCookies) != 1 || res.JarCookies[0].Value != sec || res.JarCookies[0].Name != "session" {
		t.Fatalf("jar cookies: %+v", res.JarCookies)
	}
	// The next send, with the jar, sends the real cookie.
	res = run.Send(context.Background(), Spec{Method: "GET", URL: srv.URL + "/x", Cookies: res.JarCookies}, nil, nil)
	if res.Body != "session="+sec {
		t.Fatalf("cookie sent: %q %s", res.Body, res.Error)
	}
}

// A response is the endpoint's content, not the user's: masking must not
// corrupt it where a secret only looks like part of it.
func TestResponseMaskerLeavesLegitimateContentAlone(t *testing.T) {
	const m = "••••••••"
	mask := responseMasker([]string{"123456", "admin1", "true", "", "a/b+c\"d<e>"})
	for _, c := range []struct{ in, want string }{
		{`{"n":1234567,"id":"x123456"}`, `{"n":1234567,"id":"x123456"}`}, // part of a longer token
		{`{"n":123456}`, `{"n":` + m + `}`},                              // the whole token
		{`administrator admin1`, `administrator ` + m},
		{`{"ok":true}`, `{"ok":true}`}, // shorter than minEchoSecret: never masked
		{`Bearer admin1.`, `Bearer ` + m + `.`},
		{`{"k":"a/b+c\"d<e>"}`, `{"k":"` + m + `"}`},   // JSON-escaped
		{`{"k":"a\/b+c\"d<e>"}`, `{"k":"` + m + `"}`},  // PHP-style \/ (no other escapes needed)
		{`?q=a%2Fb%2Bc%22d%3Ce%3E`, `?q=` + m},         // URL-encoded
		{"\x89PNG\x00\x01\xff", "\x89PNG\x00\x01\xff"}, // binary without the secret
	} {
		if got := mask(c.in); got != c.want {
			t.Errorf("mask(%q) = %q, want %q", c.in, got, c.want)
		}
	}
	big := strings.Repeat("x", maxBody-7) + " 123456"
	if got := mask(big); !strings.HasSuffix(got, m) || len(got) != maxBody-6+len(m) {
		t.Errorf("a 10 MB body: len %d", len(got))
	}
}

// A Basic credential holding a secret goes out base64-encoded; an endpoint
// that echoes the Authorization header must not hand it back decodable
// (issue #405).
func TestSendMasksEchoedBasicAuthCredential(t *testing.T) {
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.Header.Get("Authorization")
		w.Header().Set("X-Echo", got)
		w.Header().Set("X-Echo-Query", url.QueryEscape(got))
		b, _ := json.Marshal(map[string]string{"auth": got, "who": "alice", "cred": strings.TrimPrefix(got, "Basic ")})
		_, _ = w.Write(b)
	}))
	defer srv.Close()
	const pass = "s3cret-pass"
	b64 := base64.StdEncoding.EncodeToString([]byte("alice:" + pass))
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{
		Method:     "get",
		URL:        srv.URL,
		Auth:       Auth{Type: "basic", Username: "alice", Password: "{{p}}"},
		PostScript: `test("real", () => expect(res.json.auth).toBe("Basic ` + b64 + `"));`,
	}, map[string]string{"p": pass}, []string{pass})
	if got != "Basic "+b64 {
		t.Fatalf("sent Authorization %q, want the real credential", got)
	}
	if res.Error != "" || len(res.Tests) != 1 || !res.Tests[0].Pass {
		t.Fatalf("err=%q tests=%+v", res.Error, res.Tests)
	}
	j, _ := json.Marshal(res)
	for _, leak := range []string{b64, url.QueryEscape(b64), strings.ReplaceAll(b64, "/", `\/`), pass} {
		if strings.Contains(string(j), leak) {
			t.Fatalf("credential %q left in result: %s", leak, j)
		}
	}
	const m = "••••••••"
	if want := `{"auth":"` + m + `","cred":"` + m + `","who":"alice"}`; res.Body != want {
		t.Errorf("body = %s, want %s", res.Body, want)
	}
	if v, _ := lookupKV(res.ReqHeaders, "Authorization"); v != m {
		t.Errorf("request view Authorization = %q, want %q", v, m)
	}
	if v, _ := lookupKV(res.ResHeaders, "X-Echo"); v != m {
		t.Errorf("echoed header = %q, want %q", v, m)
	}
}

// With no secret in the credential there is nothing to hide: the username
// and the base64 stay as they are.
func TestSendLeavesNonSecretBasicAuthAlone(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(r.Header.Get("Authorization") + " alice"))
	}))
	defer srv.Close()
	b64 := base64.StdEncoding.EncodeToString([]byte("alice:plain-pass"))
	res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{
		Method: "get",
		URL:    srv.URL,
		Auth:   Auth{Type: "basic", Username: "alice", Password: "plain-pass"},
	}, map[string]string{"other": "unrelated-secret"}, []string{"unrelated-secret"})
	if want := "Basic " + b64 + " alice"; res.Body != want {
		t.Errorf("body = %q, want %q", res.Body, want)
	}
	if v, _ := lookupKV(res.ReqHeaders, "Authorization"); v != "Basic "+b64 {
		t.Errorf("request view Authorization = %q", v)
	}
}

func lookupKV(kvs []KV, key string) (string, bool) {
	for _, kv := range kvs {
		if strings.EqualFold(kv.Key, key) {
			return kv.Value, true
		}
	}
	return "", false
}

// A connection that fails sends nothing, so the timeline ends with it. The Rust
// server has the same test (rust/src/runner/pipeline.rs).
func TestTimelineOfAFailedConnection(t *testing.T) {
	closed := httptest.NewServer(http.NotFoundHandler())
	closed.Close() // nobody listens on its port any more
	untrusted := httptest.NewTLSServer(http.NotFoundHandler())
	defer untrusted.Close()
	untrusted.Config.ErrorLog = log.New(io.Discard, "", 0)
	redirects := httptest.NewServer(http.RedirectHandler(closed.URL, http.StatusFound))
	defer redirects.Close()
	for url, want := range map[string][]string{
		// What the first answer took stays when the redirect leads nowhere (#1072).
		redirects.URL:          {"Socket wait", "TCP connect", "Waiting (TTFB)", "Content download"},
		"http://nope.invalid/": {"Socket wait", "DNS lookup"},
		closed.URL:             {"Socket wait", "TCP connect"},
		untrusted.URL:          {"Socket wait", "TCP connect", "TLS handshake"},
	} {
		res := (&Runner{AllowPrivateNetwork: true}).Send(context.Background(), Spec{Method: "GET", URL: url}, map[string]string{}, nil)
		names := []string{}
		for _, p := range res.Timeline {
			names = append(names, p.Name)
		}
		if res.Error == "" || !slices.Equal(names, want) {
			t.Errorf("%s: error %q, phases %v, want %v", url, res.Error, names, want)
		}
	}
}
