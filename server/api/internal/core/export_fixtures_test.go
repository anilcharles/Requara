package core

import (
	"archive/zip"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/anilcharles/requara/server/api/internal/spec"
	"github.com/getkin/kin-openapi/openapi3"
)

// The Rust port (server/api/rust/src/core) is checked against these fixtures
// (#803). Regenerate with: go test ./internal/core -run TestCoreFixtures -update
var updateCoreFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/core")

const coreFixtureDir = "../../rust/fixtures/core"

type coreCase struct {
	Name     string `json:"name"`
	Input    any    `json:"input"`
	Expected any    `json:"expected"`
}

type errOut struct {
	Error string `json:"error"`
}

func errOrValue(v any, err error) any {
	if err != nil {
		return errOut{Error: err.Error()}
	}
	return v
}

const postmanRich = `{
 "info": {"name": "Shop API", "description": "Demo", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
 "variable": [{"key": "host", "value": "https://api.shop.test"}, {"key": "token", "value": "abc"}],
 "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}", "type": "string"}]},
 "event": [
   {"listen": "prerequest", "script": {"type": "text/javascript", "exec": ["console.log('hi')", "x=1"]}},
   {"listen": "test", "script": {"exec": "pm.test('ok')"}}
 ],
 "item": [
   {"name": "Orders", "auth": {"type": "apikey", "apikey": [{"key": "key", "value": "X-Key"}, {"key": "value", "value": "secret"}, {"key": "in", "value": "header"}]},
    "item": [
      {"name": "List orders", "request": {"method": "GET", "header": [{"key": "Accept", "value": "application/json"}],
        "url": {"raw": "{{host}}/orders?limit=10&status=open", "query": [{"key": "limit", "value": "10"}, {"key": "status", "value": "open", "disabled": true}]}},
       "response": [{"name": "ok", "code": 200, "header": [{"key": "Content-Type", "value": "application/json"}], "body": "[]"}]},
      {"name": "Create order", "request": {"method": "post", "header": [], "url": "{{host}}/orders",
        "body": {"mode": "raw", "raw": "{\"sku\": \"a\"}", "options": {"raw": {"language": "json"}}},
        "auth": {"type": "basic", "basic": [{"key": "username", "value": "u"}, {"key": "password", "value": "p"}]}},
       "event": [{"listen": "test", "script": {"exec": ["pm.test(1)"]}}]}
    ]},
   {"name": "Uploads", "request": {"method": "POST", "url": "{{host}}/upload",
     "body": {"mode": "formdata", "formdata": [{"key": "name", "value": "x", "type": "text"}, {"key": "avatar", "type": "file", "src": "a.png"}, {"key": "off", "value": "1", "disabled": true}]}}},
   {"name": "Search", "request": {"method": "POST", "url": {"raw": "{{host}}/search", "query": []},
     "body": {"mode": "urlencoded", "urlencoded": [{"key": "q", "value": "a b"}, {"key": "skip", "value": "x", "disabled": true}]}}},
   {"name": "Graph", "request": {"method": "POST", "url": "{{host}}/graphql",
     "body": {"mode": "graphql", "graphql": {"query": "{ me { id } }", "variables": "{\"a\": 1}"}}}},
   {"name": "Sign in", "request": {"method": "GET", "url": "https://x.test",
     "auth": {"type": "oauth2", "oauth2": [{"key": "grant_type", "value": "password_credentials"}, {"key": "accessTokenUrl", "value": "https://t.test"}, {"key": "clientId", "value": "c"}, {"key": "username", "value": "u"}, {"key": "password", "value": "p"}, {"key": "client_authentication", "value": "body"}]}}},
   {"name": "Plain", "request": "https://plain.test/a?x=1&y=2"}
 ]
}`

const postmanV20 = `{
 "info": {"name": "Old export", "schema": "https://schema.getpostman.com/json/collection/v2.0.0/collection.json"},
 "auth": {"type": "jwt", "jwt": [{"key": "algorithm", "value": "HS256"}, {"key": "secret", "value": "s3cr3t"}, {"key": "payload", "value": "{\"sub\": 1}"}]},
 "item": [
   {"name": "Admin", "item": [
     {"name": "Reset", "request": {"method": "DELETE", "url": "https://x.test/reset", "auth": {"type": "noauth"}}},
     {"name": "Digest", "request": {"method": "GET", "url": "https://x.test/d", "auth": {"type": "digest", "digest": [{"key": "username", "value": "d"}, {"key": "password", "value": "e"}]}}},
     {"name": "Sigv4", "request": {"method": "GET", "url": "https://x.test/s", "auth": {"type": "awsv4", "awsv4": [{"key": "accessKey", "value": "AK"}, {"key": "secretKey", "value": "SK"}, {"key": "region", "value": "eu-west-1"}, {"key": "service", "value": "execute-api"}]}}}
   ]}
 ]
}`

func parseInput(raw string) (*Collection, error) { return ParsePostman([]byte(raw)) }

func curlCases() []coreCase {
	cmds := []string{
		"curl https://api.example.com/v1/items?limit=5&q=a%20b",
		"curl -X post -H 'Content-Type: application/json' -d '{\"a\":1}' https://x.test/a",
		"curl -u user:pass https://x",
		"curl -H 'Authorization: Bearer abc' https://x",
		"curl -H 'Authorization: Custom example-value' https://x",
		"curl -F name=foo -F file=@a.png https://x",
		"curl --data-urlencode 'q=a b' https://x",
		"curl -G https://x -d a=1",
		"curl -I https://x",
		"curl https://x --json '{\"a\":1}'",
		"curl {{host}}/items?x=1#frag",
		"curl",
		"curl https://x -X",
		"ls -la",
		"curl -XPOST -H'X-Id: 7' https://x",
		"curl \\\n  -H 'Accept: text/plain' \\\n  https://x.test/plain",
		"curl.exe https://x.test",
		"curl -d $'a\\nb' https://x",
		"curl 'https://x/?a=100%'",
		"curl -d @file.json https://x",
		"curl https://x -b 'sid=1' -A agent -e http://ref.test",
		"curl --url {{host}}/a -X delete",
		"curl https://x.test -H 'Authorization: Token t' -d \"x=1\"",
		"curl https://x.test --data-binary \"{\\\"a\\\": \\\"q\\\"}\" -H 'content-type: text/plain'",
		"curl https://x.test -u",
	}
	var out []coreCase
	for _, c := range cmds {
		r, err := ParseCurl(c)
		out = append(out, coreCase{Name: c, Input: c, Expected: errOrValue(r, err)})
	}
	return out
}

func postmanCases() []coreCase {
	var out []coreCase
	for name, raw := range map[string]string{"rich": postmanRich, "v20": postmanV20} {
		c, err := parseInput(raw)
		if err != nil {
			t := err.Error()
			out = append(out, coreCase{Name: name, Input: json.RawMessage(raw), Expected: errOut{Error: t}})
			continue
		}
		exp, err := ExportPostman(*c)
		out = append(out, coreCase{Name: name, Input: json.RawMessage(raw), Expected: map[string]any{"collection": c, "export": string(exp), "exportError": errText(err)}})
	}
	for _, raw := range []string{"not json", `{"info": {"schema": "https://schema.getpostman.com/json/collection/v1.0.0/collection.json", "name": "V1"}, "item": []}`, `{"info": {}, "item": []}`} {
		c, err := parseInput(raw)
		out = append(out, coreCase{Name: "error " + raw, Input: raw, Expected: errOrValue(c, err)})
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out
}

func errText(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

// zipEntries lists the files in a zip and their contents.
func zipEntries(data []byte) ([]map[string]string, error) {
	z, err := zip.NewReader(bytes.NewReader(data), int64(len(data)))
	if err != nil {
		return nil, err
	}
	var out []map[string]string
	for _, f := range z.File {
		rc, err := f.Open()
		if err != nil {
			return nil, err
		}
		b, _ := io.ReadAll(rc)
		rc.Close()
		out = append(out, map[string]string{"name": f.Name, "content": string(b)})
	}
	return out, nil
}

func filesCases(dir string) ([]coreCase, error) {
	rich, err := parseInput(postmanRich)
	if err != nil {
		return nil, err
	}
	custom := Collection{
		Name: "Pay Gate / v2!", Description: "Notes", Variables: []runnerKV{{Key: "base", Value: "https://pay.test", Enabled: true}},
		Auth: authOAuth(), PreScript: "pre()", PostScript: "post()",
		Requests: []Request{
			{Folder: "Admin / Users", Name: "Ünïcode request", Method: "get", URL: "{{base}}/u", BodyMode: "none", Auth: authInherit(),
				Params: []runnerKV{{Key: "q", Value: "1", Enabled: false}}, Headers: []runnerKV{}, FormData: []runnerFormField{}, Examples: []Example{}},
			{Folder: "Admin / Users", Name: "Upload", Method: "POST", URL: "{{base}}/up", BodyMode: "form-data", Auth: authInherit(),
				FormData: []runnerFormField{{Key: "doc", Type: "file", FileName: "d.pdf", ContentType: "application/pdf", Enabled: true}, {Key: "t", Value: "x", Type: "text", Enabled: true}},
				Headers:  []runnerKV{}, Params: []runnerKV{}, Examples: []Example{{Name: "201", Status: 201, Body: "{}"}}},
			{Folder: "Admin / Users", Name: strings.Repeat("long name ", 12), Method: "PUT", URL: "{{base}}/x", BodyMode: "raw", Body: "line one\nline two", Auth: authBearer(),
				Headers: []runnerKV{{Key: "X", Value: "1", Enabled: true}}, Params: []runnerKV{}, FormData: []runnerFormField{}, Examples: []Example{}},
			{Folder: "Billing", Name: "Charge", Method: "POST", URL: "{{base}}/c", BodyMode: "json", Body: "{\"a\": 1}", Auth: authInherit(),
				Headers: []runnerKV{}, Params: []runnerKV{}, FormData: []runnerFormField{}, Examples: []Example{}},
			{Folder: "", Name: "Root", Method: "GET", URL: "https://root.test", BodyMode: "none", Auth: authInherit(),
				Headers: []runnerKV{}, Params: []runnerKV{}, FormData: []runnerFormField{}, Examples: []Example{}},
		},
	}
	var out []coreCase
	// In a fixed order: ranging over a map gave the cases in either order (issue #1018).
	for _, nc := range []struct {
		name string
		c    Collection
	}{{"rich", *rich}, {"custom", custom}} {
		name, c := nc.name, nc.c
		zipBytes, err := ExportFiles(c)
		if err != nil {
			return nil, err
		}
		if *updateCoreFixtures {
			if err := os.MkdirAll(dir, 0o755); err != nil {
				return nil, err
			}
			if err := os.WriteFile(filepath.Join(dir, "files-"+name+".zip"), zipBytes, 0o644); err != nil {
				return nil, err
			}
		}
		entries, err := zipEntries(zipBytes)
		if err != nil {
			return nil, err
		}
		back, err := ParseFiles(zipBytes)
		out = append(out, coreCase{Name: name, Input: c, Expected: map[string]any{"entries": entries, "roundtrip": errOrValue(back, err)}})
	}
	return out, nil
}

func bumpCases() []coreCase {
	type in struct {
		Version string           `json:"version"`
		Changes []map[string]any `json:"changes"`
	}
	cases := []in{
		{"v1.2.3", nil},
		{"1.2", []map[string]any{{"kind": "added", "breaking": false}}},
		{"v1.2.3-beta", []map[string]any{{"kind": "changed", "breaking": true}}},
		{"", nil},
		{"v2.9.9", []map[string]any{{"kind": "removed", "breaking": false}, {"kind": "added", "breaking": false}}},
		{"v0.4.x", []map[string]any{{"kind": "changed", "breaking": false}}},
	}
	var out []coreCase
	for _, c := range cases {
		var changes []spec.Change
		for _, ch := range c.Changes {
			changes = append(changes, spec.Change{Kind: ch["kind"].(string), Breaking: ch["breaking"].(bool)})
		}
		out = append(out, coreCase{Name: c.Version, Input: c, Expected: Bump(c.Version, changes)})
	}
	return out
}

func smallCases() []coreCase {
	var out []coreCase
	for _, v := range []string{"", " 2 ", "v1", "1.2", "  "} {
		out = append(out, coreCase{Name: "version " + v, Input: v, Expected: NormalizeVersion(v)})
	}
	for _, s := range []string{"Creates a charge. More text", "First line\nsecond", "  padded  ", strings.Repeat("a", 130), strings.Repeat("é", 70) + "x", strings.Repeat("ab.", 60)} {
		out = append(out, coreCase{Name: "sentence " + s[:min(len(s), 12)], Input: s, Expected: FirstSentence(s)})
	}
	for _, s := range []string{"Orders API: v2!", "  --x--  ", "", "Ünïcode", strings.Repeat("long-", 20)} {
		out = append(out, coreCase{Name: "slug " + s[:min(len(s), 12)], Input: s, Expected: Slug(s)})
	}
	return out
}

func mockCases(doc *openapi3.T) []coreCase {
	type in struct {
		Method string `json:"method"`
		Path   string `json:"path"`
		Prefer string `json:"prefer"`
		Body   string `json:"body"`
	}
	cases := []in{
		{"GET", "/v2/charges/ch_1", "", ""},
		{"POST", "/v2/charges", "", "{\"amount\": 99, \"currency\": \"eur\", \"capture\": false}"},
		{"GET", "/v2/charges", "code=400", ""},
		{"DELETE", "/v2/charges", "", ""},
		{"GET", "/nope", "", ""},
		{"GET", "/v2/charges", "", ""},
	}
	var out []coreCase
	for _, c := range cases {
		var body io.Reader
		if c.Body != "" {
			body = strings.NewReader(c.Body)
		}
		out = append(out, coreCase{Name: c.Method + " " + c.Path, Input: c, Expected: MockAnswer(doc, c.Method, c.Path, c.Prefer, body)})
	}
	return out
}

func docCases(doc *openapi3.T) ([]coreCase, error) {
	var out []coreCase
	req := RequestsFor(doc, map[string]bool{"GET /v2/charges": true}, "https://api.acme.dev")
	out = append(out, coreCase{Name: "requests-for", Input: "payments", Expected: req})
	detail, err := OperationDetail(doc, nil, "POST /v2/charges")
	out = append(out, coreCase{Name: "operation-detail", Input: "POST /v2/charges", Expected: errOrValue(detail, err)})
	out = append(out, coreCase{Name: "doc-operations", Input: "payments", Expected: DocOperations(doc)})
	return out, nil
}

func resourceCase() coreCase {
	doc := &openapi3.T{OpenAPI: "3.0.3", Info: &openapi3.Info{Title: "Items", Version: "1.0.0"}, Paths: openapi3.NewPaths()}
	AddResourceTemplate(doc)
	b, _ := json.Marshal(doc)
	var v any
	_ = json.Unmarshal(b, &v)
	return coreCase{Name: "resource-template", Input: "items", Expected: v}
}

func TestCoreFixtures(t *testing.T) {
	dir := coreFixtureDir
	payments, err := os.ReadFile("../spec/testdata/payments.yaml")
	if err != nil {
		t.Fatal(err)
	}
	doc, err := spec.Parse(payments)
	if err != nil {
		t.Fatal(err)
	}
	groups := map[string][]coreCase{
		"curl":     curlCases(),
		"postman":  postmanCases(),
		"small":    smallCases(),
		"bump":     bumpCases(),
		"mock":     mockCases(doc),
		"docs":     nil,
		"update":   updateCases(),
		"resource": {resourceCase()},
	}
	docs, err := docCases(doc)
	if err != nil {
		t.Fatal(err)
	}
	groups["docs"] = docs
	files, err := filesCases(dir + "/files")
	if err != nil {
		t.Fatal(err)
	}
	groups["files"] = files
	names := make([]string, 0, len(groups))
	for n := range groups {
		names = append(names, n)
	}
	sort.Strings(names)
	for _, name := range names {
		var buf bytes.Buffer
		enc := json.NewEncoder(&buf)
		enc.SetEscapeHTML(false)
		enc.SetIndent("", "  ")
		if err := enc.Encode(groups[name]); err != nil {
			t.Fatal(err)
		}
		want := filepath.Join(dir, "expected", name+".json")
		if *updateCoreFixtures {
			if err := os.MkdirAll(filepath.Dir(want), 0o755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(want, buf.Bytes(), 0o644); err != nil {
				t.Fatal(err)
			}
			continue
		}
		have, err := os.ReadFile(want)
		if err != nil {
			t.Fatalf("%s: %v (run with -update)", want, err)
		}
		if !bytes.Equal(have, buf.Bytes()) {
			t.Fatalf("%s is out of date (run with -update)", want)
		}
	}
}

type runnerKV = runner.KV
type runnerFormField = runner.FormField

func authOAuth() runner.Auth {
	return runner.Auth{Type: "oauth2", GrantType: "password", TokenURL: "https://t.test/token", ClientID: "cid", Scope: "read write", ClientAuth: "body"}
}

func authInherit() runner.Auth { return runner.Auth{Type: "inherit"} }

func authBearer() runner.Auth { return runner.Auth{Type: "bearer", Token: "tok"} }

func updateCases() []coreCase {
	type edit struct {
		name string
		in   OperationEdit
	}
	edits := []edit{
		{"summary only", OperationEdit{Key: "GET /v2/charges", Summary: " New summary ", Description: "d"}},
		{"method and path", OperationEdit{Key: "POST /v2/charges", Method: "put", Path: "/v2/charges/new"}},
		{"conflict", OperationEdit{Key: "GET /v2/charges", Method: "POST", Path: "/v2/charges"}},
		{"bad path", OperationEdit{Key: "GET /v2/charges", Method: "PUT", Path: "v2/x"}},
		{"unknown", OperationEdit{Key: "GET /nope"}},
		{"add field", OperationEdit{Key: "POST /v2/charges", Fields: []spec.Field{{Name: "note", Type: "string", Description: "Free text"}}}},
		{"clear body", OperationEdit{Key: "POST /v2/charges", Fields: []spec.Field{}}},
		{"duplicate field", OperationEdit{Key: "POST /v2/charges", Fields: []spec.Field{{Name: "a", Type: "string"}, {Name: "a", Type: "string"}}}},
	}
	payments, _ := os.ReadFile("../spec/testdata/payments.yaml")
	var out []coreCase
	for _, e := range edits {
		doc, err := spec.Parse(payments)
		if err != nil {
			panic(err)
		}
		key, err := UpdateOperation(context.Background(), doc, e.in)
		res := map[string]any{"key": key, "error": "", "status": 0, "operations": []string{}}
		if err != nil {
			var ee *EditError
			if errors.As(err, &ee) {
				res["status"] = ee.Status
				res["error"] = ee.Msg
			} else {
				res["error"] = err.Error()
			}
		}
		keys := []string{}
		for _, o := range spec.Operations(doc) {
			keys = append(keys, o.Key)
		}
		res["operations"] = keys
		out = append(out, coreCase{Name: e.name, Input: e.in, Expected: res})
	}
	return out
}
