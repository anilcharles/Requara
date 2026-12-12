package runner

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The fixtures the Rust port of Send is checked against (#800). Each case is a
// spec sent to a small local server; the answer is stored with what varies from
// run to run left out (the server's address, durations, the timeline, Date).
// Written by TestSendFixtures with -update; without -update it fails when stale.
const sendFixturePath = "../../rust/fixtures/runner/send.json"

type fxSendCase struct {
	Name    string            `json:"name"`
	Spec    json.RawMessage   `json:"spec"`
	Vars    map[string]string `json:"vars"`
	Secrets []string          `json:"secrets"`
	// KnownDifference: the Rust port answers differently on purpose; the text says why.
	KnownDifference string         `json:"knownDifference,omitempty"`
	Private         bool           `json:"private"` // the operator allows private networks
	Result          map[string]any `json:"result"`
	// What scripts set, which the JSON answer leaves out.
	EnvChanges        map[string]string `json:"envChanges"`
	GlobalChanges     map[string]string `json:"globalChanges"`
	CollectionChanges map[string]string `json:"collectionChanges"`
}

// fxServer is the server both ports are tested against; the Rust test serves the same answers.
func fxServer() *httptest.Server {
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		text := func(code int, ct, body string) {
			w.Header().Set("Content-Type", ct)
			w.WriteHeader(code)
			_, _ = io.WriteString(w, body)
		}
		switch r.URL.Path {
		case "/redir":
			w.Header().Set("Location", "/final")
			text(302, "text/plain", "")
		case "/final":
			text(200, "text/plain", "arrived")
		case "/cookie":
			w.Header().Add("Set-Cookie", "sid=abc123; Path=/; HttpOnly")
			w.Header().Add("Set-Cookie", "theme=dark; Path=/")
			text(200, "text/plain", "ok")
		case "/missing":
			text(404, "text/plain", "nope")
		case "/teapot":
			text(418, "text/plain", "short and stout")
		case "/sse":
			text(200, "text/event-stream", "data: one\n\nevent: two\ndata: second\n\n")
		case "/digest":
			if !strings.HasPrefix(r.Header.Get("Authorization"), "Digest ") {
				w.Header().Set("WWW-Authenticate", `Digest realm="r", nonce="abc", qop="auth", algorithm=MD5`)
				text(401, "text/plain", "challenge")
				return
			}
			text(200, "text/plain", "digest-ok")
		case "/gzip":
			if strings.Contains(r.Header.Get("Accept-Encoding"), "gzip") {
				w.Header().Set("Content-Encoding", "gzip")
				w.Header().Set("Content-Type", "text/plain")
				_, _ = w.Write([]byte{31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 202, 44, 40, 72, 77, 81, 72, 202, 79, 169, 4, 0, 192, 19, 205, 119, 11, 0, 0, 0})
				return
			}
			text(200, "text/plain", "zipped body")
		case "/secret":
			text(200, "application/json", `{"token":"`+r.URL.Query().Get("t")+`"}`)
		default:
			b, _ := io.ReadAll(r.Body)
			var buf bytes.Buffer
			enc := json.NewEncoder(&buf)
			enc.SetEscapeHTML(false)
			_ = enc.Encode(map[string]string{
				"method": r.Method, "uri": r.RequestURI, "contentType": r.Header.Get("Content-Type"),
				"authorization": r.Header.Get("Authorization"), "cookie": r.Header.Get("Cookie"),
				"xTest": r.Header.Get("X-Test"), "acceptEncoding": r.Header.Get("Accept-Encoding"), "userAgent": r.Header.Get("User-Agent"), "body": string(b),
			})
			text(200, "application/json", buf.String())
		}
	}))
}

var fxSendCases = []fxSendCase{
	{Name: "get with params, headers, variables and a bearer token", Spec: json.RawMessage(`{"method":"get","url":"{{base}}/echo?a=1","params":[{"key":"b","value":"{{v}}","enabled":true},{"key":"off","value":"x","enabled":false}],"headers":[{"key":"X-Test","value":"hello","enabled":true}],"auth":{"type":"bearer","token":"{{tok}}"}}`),
		Vars: map[string]string{"base": "http://HOSTPORT", "v": "two words", "tok": "tok-123456789"}, Secrets: []string{"tok-123456789"}},
	{Name: "post json sets the content type", Spec: json.RawMessage(`{"method":"POST","url":"http://HOSTPORT/echo","bodyMode":"json","body":"{\"n\":\"{{n}}\"}"}`), Vars: map[string]string{"n": "7"}},
	{Name: "form urlencoded body", Spec: json.RawMessage(`{"method":"POST","url":"http://HOSTPORT/echo","bodyMode":"form-urlencoded","body":"a=1&b=2"}`)},
	{Name: "basic auth hides the encoded credential", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","auth":{"type":"basic","username":"ana","password":"{{pw}}"}}`),
		Vars: map[string]string{"pw": "hunter2hunter2"}, Secrets: []string{"hunter2hunter2"}},
	{Name: "api key in the query replaces the same parameter", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo?key=old&x=1","auth":{"type":"apikey","in":"query","key":"key","value":"k-98765432"}}`),
		Secrets: []string{"k-98765432"}},
	{Name: "api key header named by an unset variable", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","auth":{"type":"apikey","in":"header","key":"{{hdr}}","value":"v"}}`)},
	{Name: "jwt bearer", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","auth":{"type":"jwt","algorithm":"HS256","secret":"s3cr3t-value","payload":"{\"sub\":\"1\",\"iat\":1000}"}}`), Secrets: []string{"s3cr3t-value"}},
	{Name: "jwt with a bad algorithm", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","auth":{"type":"jwt","algorithm":"none","secret":"s","payload":"{}"}}`)},
	{Name: "scripts set headers, variables, tests and logs", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","preScript":"pm.request.headers.add({key:'X-Test',value:'from-script'}); pm.environment.set('seen','yes'); console.log('pre')","postScript":"pm.test('is ok',()=>pm.expect(pm.response.code).to.equal(200)); pm.test('fails',()=>pm.expect(1).to.equal(2)); pm.environment.set('after','1'); console.log('post')"}`)},
	{Name: "a pre-request script that throws", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","preScript":"throw new Error('boom')"}`)},
	{Name: "scopes keep globals, collection and environment apart", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo?q={{g}}","postScript":"pm.globals.set('g2','1'); pm.collectionVariables.set('c2','2'); pm.environment.set('e2','3')","scopes":{"globals":{"g":"G"},"collection":{},"environment":{},"data":{}}}`)},
	{Name: "a URL with no scheme", Spec: json.RawMessage(`{"method":"GET","url":"HOSTPORT/echo"}`)},
	{Name: "encode off refuses a URL it cannot send as written", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo?a=b c","settings":{"encodeURL":false}}`)},
	{Name: "spaces around the URL are trimmed", Spec: json.RawMessage(`{"method":"get","url":"  http://HOSTPORT/echo?z=1\n"}`)},
	{Name: "a missing page keeps Go's status text", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/missing"}`)},
	{Name: "status 418 text", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/teapot"}`)},
	{Name: "redirects are followed", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/redir"}`)},
	{Name: "redirects are not followed when switched off", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/redir","settings":{"followRedirects":false}}`)},
	{Name: "set-cookie answers cookies", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/cookie"}`), Secrets: []string{"abc123"}},
	{Name: "stored cookies that match are sent", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","cookies":[{"domain":"127.0.0.1","path":"/","name":"s","value":"1"},{"domain":"other.test","path":"/","name":"t","value":"2"}]}`)},
	{Name: "an event stream keeps its events", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/sse"}`)},
	{Name: "digest answers the challenge", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/digest","auth":{"type":"digest","username":"u","password":"pass-word-1"}}`), Secrets: []string{"pass-word-1"}},
	{Name: "a secret the endpoint echoes is masked", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/secret?t=sup3rS3cretValue"}`), Secrets: []string{"sup3rS3cretValue"}},
	{Name: "binary body from a file", Spec: json.RawMessage(`{"method":"PUT","url":"http://HOSTPORT/echo","bodyMode":"binary","bodyFile":{"name":"a.txt","contentType":"text/plain","data":"aGVsbG8="}}`)},
	{Name: "a binary body that is not base64", Spec: json.RawMessage(`{"method":"PUT","url":"http://HOSTPORT/echo","bodyMode":"binary","bodyFile":{"name":"a.txt","data":"%%%"}}`)},
	{Name: "a gzip answer is decoded", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/gzip"}`)},
	{Name: "Accept-Encoding set by the user is kept", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","headers":[{"key":"Accept-Encoding","value":"identity","enabled":true}]}`)},
	{Name: "a user Accept-Encoding gzip is not decoded", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/gzip","headers":[{"key":"Accept-Encoding","value":"gzip","enabled":true}]}`)},
	{Name: "a HEAD request asks for no gzip", Spec: json.RawMessage(`{"method":"HEAD","url":"http://HOSTPORT/gzip"}`)},
	{Name: "dot segments stay in the path", KnownDifference: "the Rust HTTP client (url crate) resolves ./ and ../ before sending; tracked on #784", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/a/./b/../echo?x=1"}`)},
	{Name: "a refused connection", Spec: json.RawMessage(`{"method":"GET","url":"http://127.0.0.1:1/x"}`)},
	{Name: "the guard blocks a private address", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo"}`), Private: true},
	{Name: "a proxy with the wrong scheme", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","settings":{"proxy":"ftp://p.example:21"}}`)},
	{Name: "a CA certificate with no PEM in it", Spec: json.RawMessage(`{"method":"GET","url":"http://HOSTPORT/echo","settings":{"caCert":"not a certificate"}}`)},
}

func TestSendFixtures(t *testing.T) {
	srv := fxServer()
	defer srv.Close()
	host := strings.TrimPrefix(srv.URL, "http://")
	out := make([]fxSendCase, 0, len(fxSendCases))
	for _, c := range fxSendCases {
		// Private is stored the other way round: the fixture says when the guard is on.
		var spec Spec
		if err := json.Unmarshal([]byte(strings.ReplaceAll(string(c.Spec), "HOSTPORT", host)), &spec); err != nil {
			t.Fatalf("%s: %v", c.Name, err)
		}
		vars := map[string]string{}
		for k, v := range c.Vars {
			vars[k] = strings.ReplaceAll(v, "HOSTPORT", host)
		}
		r := &Runner{AllowPrivateNetwork: !c.Private}
		res := r.Send(context.Background(), spec, vars, append([]string{}, c.Secrets...))
		raw, err := json.Marshal(res)
		if err != nil {
			t.Fatal(err)
		}
		var m map[string]any
		_ = json.Unmarshal([]byte(strings.ReplaceAll(string(raw), host, "HOSTPORT")), &m)
		delete(m, "timeline")
		m["durationMs"] = 0
		if ts, ok := m["tests"].([]any); ok {
			for _, x := range ts {
				x.(map[string]any)["ms"] = 0
			}
		}
		if evs, ok := m["events"].([]any); ok {
			for _, e := range evs {
				e.(map[string]any)["atMs"] = 0
			}
		}
		if hs, ok := m["headers"].([]any); ok {
			kept := []any{}
			for _, h := range hs {
				if h.(map[string]any)["key"] != "date" {
					kept = append(kept, h)
				}
			}
			m["headers"] = kept
		}
		c.Result = m
		c.EnvChanges, c.GlobalChanges, c.CollectionChanges = res.EnvChanges, res.GlobalChanges, res.CollectionChanges
		out = append(out, c)
	}
	// The Digest answer carries a random client nonce: only its presence is stored.
	got, err := json.MarshalIndent(out, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	got = append(got, '\n')
	if *updateRunnerFixtures {
		if err := os.MkdirAll(filepath.Dir(sendFixturePath), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(sendFixturePath, got, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(sendFixturePath)
	if err != nil || string(want) != string(got) {
		t.Fatalf("%s is out of date: run go test ./internal/runner -run TestSendFixtures -update", sendFixturePath)
	}
}
