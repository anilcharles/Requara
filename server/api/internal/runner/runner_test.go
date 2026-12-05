package runner

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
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
		{"percent-encoded in the URL, plain in the row", "?q=a%20b", []KV{on("q", "a b")}, "q=a+b", Settings{}},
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
