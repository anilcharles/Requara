package runner

import (
	"context"
	"crypto/hmac"
	"crypto/md5" //nolint:gosec // test server for Digest
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func send(t *testing.T, s Spec, vars map[string]string) *Result {
	t.Helper()
	r := &Runner{AllowPrivateNetwork: true}
	if vars == nil {
		vars = map[string]string{}
	}
	return r.Send(context.Background(), s, vars, nil)
}

func TestOAuth2ClientCredentials(t *testing.T) {
	calls := 0
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/token":
			calls++
			_ = r.ParseForm()
			id, secret, _ := r.BasicAuth()
			if r.Form.Get("grant_type") != "client_credentials" || id != "cid" || secret != "s3cret" || r.Form.Get("scope") != "read" {
				http.Error(w, `{"error":"invalid_client"}`, 401)
				return
			}
			fmt.Fprint(w, `{"access_token":"tok-123","expires_in":3600}`)
		default:
			fmt.Fprint(w, r.Header.Get("Authorization"))
		}
	}))
	defer srv.Close()
	spec := Spec{Method: "GET", URL: srv.URL + "/api", Auth: Auth{Type: "oauth2", GrantType: "client_credentials", TokenURL: srv.URL + "/token", ClientID: "cid", ClientSecret: "{{secret}}", Scope: "read"}}
	for i := 0; i < 2; i++ {
		res := send(t, spec, map[string]string{"secret": "s3cret"})
		// The echoed token is masked like any secret.
		if res.Error != "" || res.Body != "Bearer ••••••••" {
			t.Fatalf("got %q %q", res.Body, res.Error)
		}
		for _, h := range res.ReqHeaders {
			if h.Key == "Authorization" && strings.Contains(h.Value, "tok-123") {
				t.Fatal("the token should be redacted in what's stored")
			}
		}
	}
	if calls != 1 {
		t.Fatalf("token fetched %d times; want it cached", calls)
	}
}

func TestJWTAndMultipartAndBinary(t *testing.T) {
	var gotAuth string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotAuth = r.Header.Get("Authorization")
		out := map[string]any{"auth": r.Header.Get("Authorization"), "ct": r.Header.Get("Content-Type")}
		if strings.HasPrefix(r.Header.Get("Content-Type"), "multipart/") {
			_ = r.ParseMultipartForm(1 << 20)
			out["name"] = r.FormValue("name")
			f, h, _ := r.FormFile("doc")
			b, _ := io.ReadAll(f)
			out["file"], out["filename"] = string(b), h.Filename
		} else {
			b, _ := io.ReadAll(r.Body)
			out["body"] = string(b)
		}
		_ = json.NewEncoder(w).Encode(out)
	}))
	defer srv.Close()

	res := send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "jwt", Secret: "k", Payload: `{"sub":"ana"}`}}, nil)
	if strings.Contains(res.Body, gotAuth) {
		t.Fatal("the echoed JWT should be masked")
	}
	var got map[string]any
	tok := strings.TrimPrefix(gotAuth, "Bearer ")
	parts := strings.Split(tok, ".")
	claims, _ := base64.RawURLEncoding.DecodeString(parts[1])
	if len(parts) != 3 || !strings.Contains(string(claims), `"sub":"ana"`) {
		t.Fatalf("jwt: %q", tok)
	}

	res = send(t, Spec{Method: "POST", URL: srv.URL, BodyMode: "form-data", FormData: []FormField{
		{Key: "name", Value: "{{who}}", Enabled: true},
		{Key: "doc", Type: "file", FileName: "a.txt", Value: base64.StdEncoding.EncodeToString([]byte("hello file")), Enabled: true},
		{Key: "skipped", Value: "x", Enabled: false},
	}}, map[string]string{"who": "ana"})
	_ = json.Unmarshal([]byte(res.Body), &got)
	if got["name"] != "ana" || got["file"] != "hello file" || got["filename"] != "a.txt" {
		t.Fatalf("multipart: %v %s", got, res.Error)
	}

	res = send(t, Spec{Method: "PUT", URL: srv.URL, BodyMode: "binary", BodyFile: &File{Name: "x.bin", ContentType: "image/png", Data: base64.StdEncoding.EncodeToString([]byte{1, 2, 3})}}, nil)
	_ = json.Unmarshal([]byte(res.Body), &got)
	if got["ct"] != "image/png" || got["body"] != "\x01\x02\x03" {
		t.Fatalf("binary: %v", got)
	}
}

func TestDigest(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		a := r.Header.Get("Authorization")
		if !strings.HasPrefix(a, "Digest ") {
			w.Header().Set("WWW-Authenticate", `Digest realm="test", qop="auth", nonce="abc123", opaque="op"`)
			w.WriteHeader(401)
			return
		}
		p := map[string]string{}
		for _, part := range splitParams(strings.TrimPrefix(a, "Digest ")) {
			k, v, _ := strings.Cut(part, "=")
			p[strings.TrimSpace(k)] = strings.Trim(strings.TrimSpace(v), `"`)
		}
		h := func(s string) string { x := md5.Sum([]byte(s)); return hex.EncodeToString(x[:]) } //nolint:gosec
		want := h(h("ana:test:pw") + ":abc123:" + p["nc"] + ":" + p["cnonce"] + ":auth:" + h("GET:"+r.URL.RequestURI()))
		if p["response"] != want {
			w.WriteHeader(403)
			return
		}
		fmt.Fprint(w, "ok")
	}))
	defer srv.Close()
	res := send(t, Spec{Method: "GET", URL: srv.URL + "/secret?x=1", Auth: Auth{Type: "digest", Username: "ana", Password: "pw"}}, nil)
	if res.Status != 200 || res.Body != "ok" {
		t.Fatalf("digest: %d %q %s", res.Status, res.Body, res.Error)
	}
}

func TestAWSSigV4KnownVector(t *testing.T) {
	// AWS's documented example (IAM ListUsers, us-east-1).
	req, _ := http.NewRequest("GET", "https://iam.amazonaws.com/?Action=ListUsers&Version=2010-05-08", nil)
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
	signAWS(req, nil, "AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "", "us-east-1", "iam", mustTime("20150830T123600Z"))
	a := req.Header.Get("Authorization")
	if !strings.HasPrefix(a, "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date, Signature=") {
		t.Fatalf("authorization: %s", a)
	}
}

// The canonical query covers every pair that is sent, read the way the server
// reads it and encoded the AWS way. Go's URL.Query() drops the first two.
func TestAWSCanonicalQueryCoversEverySentPair(t *testing.T) {
	for _, c := range []struct{ name, sent, want string }{
		{"invalid percent-encoding", "a=%zz&b=1", "a=%25zz&b=1"},
		{"a lone percent sign at the end", "a=50%&b=%4", "a=50%25&b=%254"},
		{"semicolon", "a=1;c=2&b=1", "a=1%3Bc%3D2&b=1"},
		{"semicolon in a name", "a;b=1", "a%3Bb=1"},
		{"repeated keys, sorted by name then value", "b=2&a=1&b=1&a=%20x&b=10", "a=%20x&a=1&b=1&b=10&b=2"},
		{"valueless key", "flag&a=1", "a=1&flag="},
		{"empty value", "a=&b", "a=&b="},
		{"valid percent-encoding is not encoded twice", "q=a%20b&e=%2f&u=%C3%A9", "e=%2F&q=a%20b&u=%C3%A9"},
		{"plus is a space, %2B a plus", "q=a+b&p=1%2B1", "p=1%2B1&q=a%20b"},
		{"unreserved kept, the rest encoded", "k=A-z_0.9~&r=/x:y*,!(')@$", "k=A-z_0.9~&r=%2Fx%3Ay%2A%2C%21%28%27%29%40%24"},
		{"an equals sign in a value", "a=b=c", "a=b%3Dc"},
		{"empty pairs are not parameters", "a=1&&b=2&", "a=1&b=2"},
		{"names compared apart from values", "a-b=1&a=2", "a=2&a-b=1"},
		{"sorted by encoded name", "b=1&B=2&%7A=3&a%20=4", "B=2&a%20=4&b=1&z=3"},
		{"no query", "", ""},
	} {
		if got := awsCanonicalQuery(c.sent); got != c.want {
			t.Errorf("%s: %q gives %q, want %q", c.name, c.sent, got, c.want)
		}
	}
}

// awsSignature computes a SigV4 signature on its own, from a canonical query
// written out by hand, for the headers named in SignedHeaders.
func awsSignature(method, path, canonicalQuery string, h http.Header, host, signedHeaders, secret, region, service string) string {
	mac := func(key []byte, s string) []byte {
		m := hmac.New(sha256.New, key)
		m.Write([]byte(s))
		return m.Sum(nil)
	}
	sum := func(s string) string { x := sha256.Sum256([]byte(s)); return hex.EncodeToString(x[:]) }
	canonical := method + "\n" + path + "\n" + canonicalQuery + "\n"
	for _, n := range strings.Split(signedHeaders, ";") {
		v := h.Get(n)
		if n == "host" {
			v = host
		}
		canonical += n + ":" + strings.TrimSpace(v) + "\n"
	}
	canonical += "\n" + signedHeaders + "\n" + h.Get("X-Amz-Content-Sha256")
	date := h.Get("X-Amz-Date")
	scope := date[:8] + "/" + region + "/" + service + "/aws4_request"
	key := mac(mac(mac(mac([]byte("AWS4"+secret), date[:8]), region), service), "aws4_request")
	return hex.EncodeToString(mac(key, "AWS4-HMAC-SHA256\n"+date+"\n"+scope+"\n"+sum(canonical)))
}

func signedWith(authorization string) (signedHeaders, signature string) {
	_, rest, _ := strings.Cut(authorization, "SignedHeaders=")
	signedHeaders, signature, _ = strings.Cut(rest, ", Signature=")
	return signedHeaders, signature
}

// The signature is the one for the full canonical query. The expected values
// were computed with botocore's SigV4Auth (AWS's Python SDK) for the same
// request; the last one is AWS's documented IAM ListUsers example signed with
// the headers signAWS signs.
func TestAWSSigV4SignsTheSentQuery(t *testing.T) {
	const secret = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY"
	for _, c := range []struct{ name, query, canonical, botocore string }{
		{"invalid percent-encoding", "a=%zz&b=1", "a=%25zz&b=1", "d931acfc54b981ef92ead7b33abcfbab4f364178dd66adcaf56ce7a3e1977de6"},
		{"semicolon", "a=1;c=2&b=1", "a=1%3Bc%3D2&b=1", "f25dc83ff013251490276ed426ec01268e72cf64431988f8f383cada787911bc"},
		{"repeated keys", "b=2&a=1&b=1&a=%20x", "a=%20x&a=1&b=1&b=2", "c4b23b2cad8a7f8f8c6f933fe49c19b329e407ce6923315e87ab4b837f9d49cc"},
		{"valueless key", "flag&a=1", "a=1&flag=", "b4f31939191cf901245b0bd395ec8cf0b8e195854d245e8950d744a88b5e1000"},
		{"AWS's example", "Action=ListUsers&Version=2010-05-08", "Action=ListUsers&Version=2010-05-08", "acdc3951e016a00f8339576de38186a503d030905fc8fc51393f4abc08932b09"},
	} {
		req, _ := http.NewRequest("GET", "https://example.amazonaws.com/", nil)
		req.URL.RawQuery = c.query
		signAWS(req, nil, "AKIDEXAMPLE", secret, "", "us-east-1", "service", mustTime("20150830T123600Z"))
		if req.URL.RawQuery != c.query {
			t.Errorf("%s: signing changed the query to %q", c.name, req.URL.RawQuery)
		}
		signed, got := signedWith(req.Header.Get("Authorization"))
		if signed != "host;x-amz-content-sha256;x-amz-date" {
			t.Errorf("%s: signed headers %q", c.name, signed)
		}
		if want := awsSignature("GET", "/", c.canonical, req.Header, "example.amazonaws.com", signed, secret, "us-east-1", "service"); got != want {
			t.Errorf("%s: signature %s, want %s (for %q)", c.name, got, want, c.canonical)
		}
		if got != c.botocore {
			t.Errorf("%s: signature %s, botocore gives %s", c.name, got, c.botocore)
		}
	}
}

func TestCookiesRoundTrip(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.SetCookie(w, &http.Cookie{Name: "sid", Value: "s1", Path: "/"})
		fmt.Fprint(w, r.Header.Get("Cookie"))
	}))
	defer srv.Close()
	res := send(t, Spec{Method: "GET", URL: srv.URL}, nil)
	if len(res.Cookies) != 1 || res.Cookies[0].Name != "sid" {
		t.Fatalf("cookies: %+v", res.Cookies)
	}
	res = send(t, Spec{Method: "GET", URL: srv.URL + "/x", Cookies: res.Cookies}, nil)
	if res.Body != "sid=s1" {
		t.Fatalf("cookie header: %q", res.Body)
	}
}

func mustTime(s string) time.Time {
	t, err := time.Parse("20060102T150405Z", s)
	if err != nil {
		panic(err)
	}
	return t
}

// Auth is applied after the pre-request script, so a script can set its token.
func TestAuthAfterPreRequestScript(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprint(w, r.Header.Get("Authorization"), "|", r.URL.Query().Get("k"))
	}))
	defer srv.Close()
	res := send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "bearer", Token: "{{tok}}"}, PreScript: `env.set("tok", "from-script")`}, nil)
	if res.Body != "Bearer from-script|" {
		t.Fatalf("bearer: %q %s", res.Body, res.Error)
	}
	// An empty bearer token sends no Authorization header (#162).
	res = send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "bearer", Token: ""}}, nil)
	if res.Body != "|" {
		t.Fatalf("empty bearer: %q %s", res.Body, res.Error)
	}
	res = send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "apikey", Key: "k", Value: "{{v}}", In: "query"}, PreScript: `env.set("v", "42")`}, nil)
	if res.Body != "|42" {
		t.Fatalf("api key in query: %q", res.Body)
	}
}

// A header API key with an empty name (after substitution) sends no header,
// as the code snippet shows; Go's net/http refuses a header with an empty name.
func TestAPIKeyHeaderEmptyKey(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		for k, v := range r.Header {
			fmt.Fprintf(w, "%s=%s;", k, v)
		}
	}))
	defer srv.Close()
	for _, key := range []string{""} {
		res := send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "apikey", Key: key, Value: "abc123", In: "header"}}, nil)
		if res.Error != "" || strings.Contains(res.Body, "abc123") {
			t.Fatalf("key %q: body %q error %q", key, res.Body, res.Error)
		}
	}
	res := send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "apikey", Key: "X-Key", Value: "abc123", In: "header"}}, nil)
	if !strings.Contains(res.Body, "X-Key=[abc123]") {
		t.Fatalf("named key: %q %s", res.Body, res.Error)
	}
}

// A header API key whose name is an unset variable fails with a message
// naming the variable, not net/http's invalid header field name.
func TestAPIKeyHeaderUnresolvedKey(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {}))
	defer srv.Close()
	res := send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "apikey", Key: "{{missing}}", Value: "abc", In: "header"}}, nil)
	if res.Error != `variable "missing" is not set` {
		t.Fatalf("error %q", res.Error)
	}
	res = send(t, Spec{Method: "GET", URL: srv.URL, Auth: Auth{Type: "apikey", Key: "{{k}}", Value: "abc", In: "header"}, PreScript: `env.set("k", "X-Key")`}, nil)
	if res.Error != "" {
		t.Fatalf("resolved key: %q", res.Error)
	}
}

// A payload that is valid JSON but not an object (null, an array, a number, a
// string, a boolean) must be the same error, not a panic or a JSON error.
func TestSignJWTNullPayload(t *testing.T) {
	for _, payload := range []string{"null", " null ", "[1]", "5", `"x"`, "true", "[]"} {
		_, err := signJWT("HS256", "k", payload)
		if err == nil || err.Error() != "JWT payload must be a JSON object" {
			t.Fatalf("payload %q: got error %v", payload, err)
		}
	}
}

// A username with a quote or a backslash still makes a valid Digest header (RFC 7616 quoted-string).
func TestDigestEscapesQuotedValues(t *testing.T) {
	out, err := digestAuthorization(`Digest realm="test", qop="auth", nonce="abc"`, "GET", "/x", `a"b\c`, "pw")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out, `username="a\"b\\c"`) || !strings.Contains(out, `realm="test"`) {
		t.Fatalf("header not escaped: %s", out)
	}
}
