package runner

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"testing"
)

// The fixtures the Rust port of the request runner's helpers is checked
// against (#800). Regenerate after changing the Go code:
//
//	cd server/api && go test ./internal/runner -run TestExportRunnerFixtures -update
//
// Without -update the test fails when the committed file is out of date.
var updateRunnerFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/runner/helpers.json")

const runnerFixturePath = "../../rust/fixtures/runner/helpers.json"

type fxStr struct {
	In  string `json:"in"`
	Out string `json:"out"`
}

type fxSubst struct {
	In   string            `json:"in"`
	Vars map[string]string `json:"vars"`
	Out  string            `json:"out"`
}

type fxSplit struct {
	In       string `json:"in"`
	Base     string `json:"base"`
	Query    string `json:"query"`
	Fragment string `json:"fragment"`
}

type fxUnsend struct {
	Base  string `json:"base"`
	Query string `json:"query"`
	Out   string `json:"out"`
}

type fxHas struct {
	Raw   string `json:"raw"`
	Key   string `json:"key"`
	Value string `json:"value"`
	Out   bool   `json:"out"`
}

type fxAppend struct {
	Raw  string `json:"raw"`
	Pair string `json:"pair"`
	Out  string `json:"out"`
}

type fxSet struct {
	Raw  string `json:"raw"`
	Pair string `json:"pair"`
	Key  string `json:"key"`
	Mode string `json:"mode"` // written: the key as written | decoded: the key decoded
	Out  string `json:"out"`
}

type fxRedact struct {
	Secrets []string `json:"secrets"`
	In      string   `json:"in"`
	Out     string   `json:"out"`
}

type fxToken struct {
	S    string `json:"s"`
	Tok  string `json:"tok"`
	With string `json:"with"`
	Out  string `json:"out"`
}

type runnerFixtures struct {
	WithScheme          []fxStr    `json:"withScheme"`
	Substitute          []fxSubst  `json:"substitute"`
	WireQuery           []fxStr    `json:"wireQuery"`
	ControlsEncoded     []fxStr    `json:"controlsEncoded"`
	EncodePathControls  []fxStr    `json:"encodePathControls"`
	SplitURL            []fxSplit  `json:"splitURL"`
	UnsendableAsWritten []fxUnsend `json:"unsendableAsWritten"`
	QueryDecode         []fxStr    `json:"queryDecode"`
	QueryHas            []fxHas    `json:"queryHas"`
	QueryHasWritten     []fxHas    `json:"queryHasWritten"`
	AppendQuery         []fxAppend `json:"appendQuery"`
	SetQuery            []fxSet    `json:"setQuery"`
	Redactor            []fxRedact `json:"redactor"`
	ResponseMasker      []fxRedact `json:"responseMasker"`
	ReplaceToken        []fxToken  `json:"replaceToken"`
}

func buildRunnerFixtures() runnerFixtures {
	var fx runnerFixtures
	for _, in := range []string{
		"api.example.com/users", "example.com:8443?a=1", "localhost:8080/health", "LOCALHOST",
		"127.0.0.1:3000", "[::1]:8080/x", "printer.local/status", "user:pw@localhost/x",
		"notlocal.com", "http://example.com", "https://localhost", "  example.com  ", "",
		"[::1]/x", "[::1", "a:b:c/x", "[fe80::1]x", "api.example.com/a?b=c@localhost",
	} {
		fx.WithScheme = append(fx.WithScheme, fxStr{In: in, Out: withScheme(in)})
	}

	vars := map[string]string{"base": "https://x", "q": "1", "spaced": "ok", "a.b-c": "dot", "x": "1"}
	for _, in := range []string{
		"{{base}}/get?q={{q}}", "{{ spaced }}", "{{missing}}", "{{a.b-c}}", "{{ bad name }}",
		"{{ x }}{{x}}", "no variables here", "{{}}", "{{base", "{{ base }}}", "{{\tbase\n}}",
	} {
		fx.Substitute = append(fx.Substitute, fxSubst{In: in, Vars: vars, Out: Substitute(in, vars)})
	}

	for _, in := range []string{
		"a b", "q=\"x\"", "<tag>", "it's", "é", "%20 already", "tab\there", "x\x7fy",
		"plain=1&x=2", "100%", "a+b", "",
	} {
		fx.WireQuery = append(fx.WireQuery, fxStr{In: in, Out: wireQuery(in)})
	}
	for _, in := range []string{"a\tb", "\x7f", "é\x01", "clean", "x\u2028y"} {
		fx.ControlsEncoded = append(fx.ControlsEncoded, fxStr{In: in, Out: controlsEncoded(in)})
	}
	for _, in := range []string{
		"https://h.example/pa\tth?x", "https://h\tost/x", "noscheme/a\tb", "https://h.example",
		"https://h/a/b\x7f", "https://h/a\x01/b/\tc",
	} {
		fx.EncodePathControls = append(fx.EncodePathControls, fxStr{In: in, Out: encodePathControls(in)})
	}
	for _, in := range []string{
		"https://h/p?q=1#frag", "https://h/p#f?x", "https://h?a=1?b", "plain", "a#b#c", "", "?x",
	} {
		base, query, fragment := splitURL(in)
		fx.SplitURL = append(fx.SplitURL, fxSplit{In: in, Base: base, Query: query, Fragment: fragment})
	}
	for _, c := range [][2]string{
		{"https://h/a b", ""}, {"https://h/é", ""}, {"https://h/x", "a\"b"}, {"https://h/x", "a#b"},
		{"https://h/x", "a=1&b=2"}, {"https://h/x", "tab\tx"}, {"https://h/x", "a%20b"},
		{"https://h/x", "café"}, {"https://h/ok", "q=1"}, {"https://h/x\x01", ""},
		{"https://h/a\u00a0b", ""}, {"https://h/x", "a<b"}, {"https://h/x", "a'b"}, {"https://h/x", "\x7f"},
		{"https://h/x", "x\u0085"}, {"https://h/x", "a\nb"}, {"", ""},
	} {
		fx.UnsendableAsWritten = append(fx.UnsendableAsWritten, fxUnsend{Base: c[0], Query: c[1], Out: unsendableAsWritten(c[0], c[1])})
	}
	for _, in := range []string{"a%20b", "a+b", "100%", "%41%42", "%zz", "é", "x%2", "a%2Bb", "%"} {
		fx.QueryDecode = append(fx.QueryDecode, fxStr{In: in, Out: queryDecode(in)})
	}
	for _, c := range [][3]string{
		{"a=1&b=2", "a", "1"}, {"a=1", "a", "1"}, {"a=%31", "a", "1"}, {"x=1&x=2", "x", "2"},
		{"", "a", ""}, {"a", "a", ""}, {"a=1+2", "a", "1 2"}, {"a=b=c", "a", "b=c"}, {"a=%zz", "a", "%zz"},
	} {
		fx.QueryHas = append(fx.QueryHas, fxHas{Raw: c[0], Key: c[1], Value: c[2], Out: queryHas(c[0], c[1], c[2])})
	}
	for _, c := range [][3]string{
		{"a=1", "a", "1"}, {"a=%31", "a", "1"}, {"a", "a", ""}, {"a=", "a", ""}, {"a", "a", "x"},
		{"", "", ""}, {"a=1&a=1", "a", "1"},
	} {
		fx.QueryHasWritten = append(fx.QueryHasWritten, fxHas{Raw: c[0], Key: c[1], Value: c[2], Out: queryHasWritten(c[0], c[1], c[2])})
	}
	for _, c := range [][2]string{
		{"", "a=1"}, {"a=1", "b=2"}, {"a=1&", "b=2"}, {"a=1&&", "b=2"},
	} {
		fx.AppendQuery = append(fx.AppendQuery, fxAppend{Raw: c[0], Pair: c[1], Out: appendQuery(c[0], c[1])})
	}
	for _, c := range [][4]string{
		{"a=1&b=2&a=3", "a=9", "a", "written"}, {"b=2", "a=9", "a", "written"}, {"", "a=9", "a", "written"},
		{"a=1&&b=2", "a=9", "a", "written"}, {"%61=1&b=2", "a=9", "a", "written"},
		{"%61=1&b=2", "a=9", "a", "decoded"}, {"a=1&a=2", "a=9", "b", "decoded"},
	} {
		key := c[2]
		hasKey := func(k string) bool { return k == key }
		if c[3] == "decoded" {
			hasKey = func(k string) bool { return queryDecode(k) == key }
		}
		fx.SetQuery = append(fx.SetQuery, fxSet{Raw: c[0], Pair: c[1], Key: c[2], Mode: c[3], Out: setQuery(c[0], c[1], hasKey)})
	}
	for _, c := range []struct {
		secrets []string
		in      string
	}{
		{[]string{"secret-token-123", "abc", "1234"}, "Bearer secret-token-123 abc 1234"},
		{[]string{"abcd", "abcdefgh"}, "abcdefgh abcd"},
		{[]string{"tok-long-value"}, "nothing here"},
		{nil, "plain"},
	} {
		fx.Redactor = append(fx.Redactor, fxRedact{Secrets: c.secrets, In: c.in, Out: redactor(c.secrets)(c.in)})
	}
	for _, c := range []struct {
		secrets []string
		in      string
	}{
		{[]string{"s3cr3t-value"}, "token s3cr3t-value here"},
		{[]string{"s3cr3t-value"}, "xs3cr3t-valuex"},
		{[]string{"a\"b-long-secret"}, "{\"k\":\"a\\\"b-long-secret\"}"},
		{[]string{"a b/c-long"}, "q=a+b%2Fc-long and a%20b%2Fc-long"},
		{[]string{"x/y-secret-1"}, "x\\/y-secret-1 and x/y-secret-1"},
		{[]string{"<tag>&val-long"}, "\\u003ctag\\u003e\\u0026val-long"},
		{[]string{"short"}, "short value"},
		{[]string{"tok\u2028long"}, "tok\\u2028long"},
		{[]string{"ab\tcd-long"}, "ab\\tcd-long"},
		{[]string{"nothing-to-find"}, "plain text"},
	} {
		fx.ResponseMasker = append(fx.ResponseMasker, fxRedact{Secrets: c.secrets, In: c.in, Out: responseMasker(c.secrets)(c.in)})
	}
	for _, c := range [][3]string{
		{"a abc abcd", "abc", "X"}, {"xabc abc", "abc", "X"}, {"abc_ abc", "abc", "X"}, {"-abc-", "abc", "X"},
		{"abcabc", "abc", "X"}, {"a.b.", ".b", "X"}, {"héabc abc", "abc", "X"},
	} {
		fx.ReplaceToken = append(fx.ReplaceToken, fxToken{S: c[0], Tok: c[1], With: c[2], Out: replaceToken(c[0], c[1], c[2])})
	}
	return fx
}

func TestExportRunnerFixtures(t *testing.T) {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(buildRunnerFixtures()); err != nil {
		t.Fatal(err)
	}
	if *updateRunnerFixtures {
		if err := os.MkdirAll(filepath.Dir(runnerFixturePath), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(runnerFixturePath, buf.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(runnerFixturePath)
	if err != nil {
		t.Fatalf("%v (write it with -update)", err)
	}
	if !bytes.Equal(want, buf.Bytes()) {
		t.Fatal("rust/fixtures/runner/helpers.json is out of date: run with -update")
	}
}

// ----- Auth fixtures (#816) -----

const authFixtureDir = "../../rust/fixtures/runner"

// fixtureTokenURL stands in for the local test server's URL in the fixtures.
const fixtureTokenURL = "https://idp.example.test/oauth/token"

func writeAuthFixture(t *testing.T, name string, v any) {
	t.Helper()
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	b = append(b, '\n')
	path := filepath.Join(authFixtureDir, name)
	if *updateRunnerFixtures {
		if err := os.MkdirAll(authFixtureDir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, b, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(want, b) {
		t.Errorf("%s is out of date: run go test ./internal/runner -run TestAuthFixtures -update", name)
	}
}

func errText(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

type jwtCase struct {
	Alg     string `json:"alg"`
	Secret  string `json:"secret"`
	Payload string `json:"payload"`
	Token   string `json:"token,omitempty"`
	Error   string `json:"error,omitempty"`
}

type awsSignCase struct {
	Name          string            `json:"name"`
	Method        string            `json:"method"`
	URL           string            `json:"url"`
	Headers       map[string]string `json:"headers,omitempty"`
	Body          string            `json:"body"`
	AccessKey     string            `json:"accessKey"`
	SecretKey     string            `json:"secretKey"`
	SessionToken  string            `json:"sessionToken"`
	Region        string            `json:"region"`
	Service       string            `json:"service"`
	Now           string            `json:"now"`
	AmzDate       string            `json:"amzDate"`
	ContentSHA    string            `json:"contentSha256"`
	SecurityToken string            `json:"securityToken"`
	Authorization string            `json:"authorization"`
}

type digestCase struct {
	Name      string `json:"name"`
	Challenge string `json:"challenge"`
	Method    string `json:"method"`
	URI       string `json:"uri"`
	Username  string `json:"username"`
	Password  string `json:"password"`
	Cnonce    string `json:"cnonce"`
	Out       string `json:"out,omitempty"`
	Error     string `json:"error,omitempty"`
}

type authorizeCase struct {
	AuthURL     string `json:"authUrl"`
	ClientID    string `json:"clientId"`
	Scope       string `json:"scope"`
	Audience    string `json:"audience"`
	PKCE        string `json:"pkce"`
	RedirectURI string `json:"redirectUri"`
	State       string `json:"state"`
	Verifier    string `json:"verifier"`
	Out         string `json:"out,omitempty"`
	Error       string `json:"error,omitempty"`
}

type tokenSeen struct {
	Form          string `json:"form"`
	Authorization string `json:"authorization"`
	ContentType   string `json:"contentType"`
	Accept        string `json:"accept"`
}

type tokenCase struct {
	Name     string    `json:"name"`
	Exchange bool      `json:"exchange,omitempty"`
	Grant    string    `json:"grant,omitempty"`
	Auth     Auth      `json:"auth"`
	Code     string    `json:"code,omitempty"`
	Verifier string    `json:"verifier,omitempty"`
	Redirect string    `json:"redirectUri,omitempty"`
	Reply    string    `json:"reply"`
	Request  tokenSeen `json:"request"`
	Tokens   *TokenSet `json:"tokens,omitempty"`
	Error    string    `json:"error,omitempty"`
}

func TestAuthFixtures(t *testing.T) {
	t.Run("jwt", func(t *testing.T) {
		in := []jwtCase{
			{Alg: "HS256", Secret: "k", Payload: `{"sub":"ana","iat":1700000000}`},
			{Alg: "HS384", Secret: "s3cret", Payload: `{"iss":"requara","aud":["a","b"],"exp":1900000000,"iat":1700000000}`},
			{Alg: "HS512", Secret: "k", Payload: `{"z":1,"a":{"y":true,"x":null},"iat":1700000000}`},
			{Alg: "hs512", Secret: "k", Payload: `{"iat":1700000000}`},
			{Alg: "", Secret: "k", Payload: `{"iat":1700000000}`},
			{Alg: "HS256", Secret: "k", Payload: `{"html":"<a&b>","ctl":"x\ny\tz\u0001","u":"\u2028 é","iat":1700000000}`},
			{Alg: "HS256", Secret: "k", Payload: `{"f":1.5,"big":12345678901234567890,"tiny":0.0000001,"huge":1e21,"neg":-0.25,"int":3600,"iat":1700000000}`},
			{Alg: "HS256", Secret: "k", Payload: `{"sub":"ana","iat":1700000000,"iat":1700000001}`},
			{Alg: "RS256", Secret: "k", Payload: `{"iat":1700000000}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1} x`},
			{Alg: "HS256", Secret: "k", Payload: `{"a" 1}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1,}`},
			{Alg: "HS256", Secret: "k", Payload: `[1,]`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":tru}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":"x`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1`},
			{Alg: "HS256", Secret: "k", Payload: `01`},
			{Alg: "HS256", Secret: "k", Payload: `-`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1.}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":"\q"}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1e}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":nul}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":"\u12"}`},
			{Alg: "HS256", Secret: "k", Payload: `{"a":"\x"}`},
			{Alg: "HS256", Secret: "k", Payload: "{\"a\":\"b\tc\"}"},
			{Alg: "HS256", Secret: "k", Payload: `{"a":1,"iat":1700000000}  `},
			{Alg: "HS256", Secret: "k", Payload: `  {"a":1,"iat":1700000000}  `},
			{Alg: "HS256", Secret: "k", Payload: `{"a":-0.5e+3,"b":[true,false,null],"iat":1700000000}`},
			{Alg: "HS256", Secret: "k", Payload: `{"sub":}`},
		}
		for i := range in {
			tok, err := signJWT(in[i].Alg, in[i].Secret, in[i].Payload)
			in[i].Token, in[i].Error = tok, errText(err)
		}
		writeAuthFixture(t, "auth-jwt.json", in)
	})

	t.Run("aws-canonical-query", func(t *testing.T) {
		type qCase struct {
			Raw       string `json:"raw"`
			Canonical string `json:"canonical"`
		}
		var in []qCase
		for _, raw := range []string{
			"", "a=%zz&b=1", "a=50%&b=%4", "a=1;c=2&b=1", "a;b=1", "b=2&a=1&b=1&a=%20x&b=10",
			"flag&a=1", "a=&b", "q=a%20b&e=%2f&u=%C3%A9", "q=a+b&p=1%2B1", "k=A-z_0.9~&r=/x:y*,!(')@$",
			"a=b=c", "a=1&&b=2&", "a-b=1&a=2", "b=1&B=2&%7A=3&a%20=4", "Action=ListUsers&Version=2010-05-08",
		} {
			in = append(in, qCase{raw, awsCanonicalQuery(raw)})
		}
		writeAuthFixture(t, "auth-aws-query.json", in)
	})

	t.Run("aws-sign", func(t *testing.T) {
		const secret = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY"
		in := []awsSignCase{
			{Name: "aws example", Method: "GET", URL: "https://iam.amazonaws.com/?Action=ListUsers&Version=2010-05-08", Headers: map[string]string{"Content-Type": "application/x-www-form-urlencoded; charset=utf-8"}, AccessKey: "AKIDEXAMPLE", SecretKey: secret, Region: "us-east-1", Service: "iam", Now: "20150830T123600Z"},
			{Name: "invalid percent", Method: "GET", URL: "https://example.amazonaws.com/?a=%zz&b=1", AccessKey: "AKIDEXAMPLE", SecretKey: secret, Region: "us-east-1", Service: "service", Now: "20150830T123600Z"},
			{Name: "semicolon", Method: "GET", URL: "https://example.amazonaws.com/?a=1;c=2&b=1", AccessKey: "AKIDEXAMPLE", SecretKey: secret, Region: "us-east-1", Service: "service", Now: "20150830T123600Z"},
			{Name: "session token and body", Method: "POST", URL: "https://sqs.eu-west-2.amazonaws.com/123/queue?x=2", Headers: map[string]string{"Content-Type": "application/json", "X-Amz-Target": "AmazonSQS.SendMessage", "Accept": "application/json"}, Body: `{"QueueUrl":"q","MessageBody":"hello"}`, AccessKey: "AKIDEXAMPLE", SecretKey: secret, SessionToken: "FwoGZXIvYXdzE-token", Region: "eu-west-2", Service: "sqs", Now: "20261211T093000Z"},
			{Name: "path escaping", Method: "PUT", URL: "https://bucket.example.com/a%20b/c%2Fd?acl", Body: "data", AccessKey: "AK", SecretKey: "sk", Region: "auto", Service: "s3", Now: "20261231T235959Z"},
			{Name: "no path", Method: "GET", URL: "https://example.com", AccessKey: "AK", SecretKey: "sk", Region: "us-east-1", Service: "execute-api", Now: "20260101T000000Z"},
		}
		for i := range in {
			c := &in[i]
			req, err := http.NewRequest(c.Method, c.URL, nil)
			if err != nil {
				t.Fatal(err)
			}
			for k, v := range c.Headers {
				req.Header.Set(k, v)
			}
			signAWS(req, []byte(c.Body), c.AccessKey, c.SecretKey, c.SessionToken, c.Region, c.Service, mustTime(c.Now))
			c.AmzDate = req.Header.Get("X-Amz-Date")
			c.ContentSHA = req.Header.Get("X-Amz-Content-Sha256")
			c.SecurityToken = req.Header.Get("X-Amz-Security-Token")
			c.Authorization = req.Header.Get("Authorization")
		}
		writeAuthFixture(t, "auth-aws-sign.json", in)
	})

	t.Run("digest", func(t *testing.T) {
		in := []digestCase{
			{Name: "md5 qop auth with opaque", Challenge: `Digest realm="test", qop="auth", nonce="abc123", opaque="op"`, Method: "GET", URI: "/secret?x=1"},
			{Name: "sha-256", Challenge: `Digest realm="api", qop="auth", algorithm=SHA-256, nonce="n0nce"`, Method: "POST", URI: "/items"},
			{Name: "lower-case algorithm name", Challenge: `Digest realm="api", algorithm=sha-256, nonce="n0nce"`, Method: "GET", URI: "/"},
			{Name: "no qop", Challenge: `Digest realm="old", nonce="xyz"`, Method: "DELETE", URI: "/a/b"},
			{Name: "unquoted and spaced parameters", Challenge: `Digest realm=legacy , nonce=q1 , qop=auth`, Method: "GET", URI: "/u"},
			{Name: "quoted comma in realm", Challenge: `Digest realm="a, b", qop="auth,auth-int", nonce="n", opaque="o"`, Method: "GET", URI: "/c"},
			{Name: "auth-int counts as auth", Challenge: `Digest realm="r", qop="auth-int", nonce="n"`, Method: "GET", URI: "/x"},
			{Name: "user with colon and unicode", Challenge: `Digest realm="r", nonce="n"`, Method: "GET", URI: "/", Username: "ana:b", Password: "p\u00e4ss"},
			{Name: "not digest", Challenge: `Basic realm="r"`, Method: "GET", URI: "/"},
			{Name: "unknown algorithm", Challenge: `Digest realm="r", algorithm=SHA-512, nonce="n"`, Method: "GET", URI: "/"},
		}
		for i := range in {
			c := &in[i]
			if c.Username == "" {
				c.Username = "ana"
			}
			if c.Password == "" {
				c.Password = "pw"
			}
			c.Cnonce = "0a1b2c3d4e5f6071"
			out, err := digestWithCnonce(c.Challenge, c.Method, c.URI, c.Username, c.Password, c.Cnonce)
			c.Out, c.Error = out, errText(err)
		}
		writeAuthFixture(t, "auth-digest.json", in)
	})

	t.Run("pkce", func(t *testing.T) {
		type pkceCase struct {
			Method   string `json:"method"`
			Verifier string `json:"verifier"`
			Out      string `json:"out"`
		}
		var in []pkceCase
		for _, c := range [][2]string{
			{"S256", "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"}, {"", "verifier-1"}, {"s256", "v"},
			{"plain", "plain-verifier"}, {"PLAIN", "PLAIN"}, {"off", "x"}, {"other", "x"},
		} {
			in = append(in, pkceCase{c[0], c[1], PKCEChallenge(c[0], c[1])})
		}
		writeAuthFixture(t, "auth-pkce.json", in)
	})

	t.Run("authorize-url", func(t *testing.T) {
		in := []authorizeCase{
			{AuthURL: "https://auth.example.com/authorize", ClientID: "cid", Scope: "openid profile", Audience: "https://api.example.com", PKCE: "S256", RedirectURI: "http://127.0.0.1:4321/callback", State: "st8", Verifier: "ver1fier"},
			{AuthURL: "https://auth.example.com/authorize?prompt=login&scope=old", ClientID: "cid", Scope: "read", PKCE: "plain", RedirectURI: "https://app.example/cb", State: "s", Verifier: "plainv"},
			{AuthURL: "https://auth.example.com/authorize", ClientID: "cid", RedirectURI: "http://x/cb", State: "s"},
			{AuthURL: "https://auth.example.com/authorize", ClientID: "cid", PKCE: "off", RedirectURI: "http://x/cb", State: "s", Verifier: "v"},
			{AuthURL: "HTTPS://Idp.Example:443/Authorize?x=1#frag", ClientID: "cid", RedirectURI: "http://x/cb", State: "s"},
			{AuthURL: "https://idp.example?x=1", ClientID: "cid", RedirectURI: "http://x/cb", State: "s"},
			{AuthURL: "https://idp.example/a/../b/./c", ClientID: "cid", RedirectURI: "http://x/cb", State: "s"},
			{AuthURL: "not a url", ClientID: "cid", RedirectURI: "http://x/cb", State: "s"},
			{AuthURL: "https://auth.example.com/authorize", RedirectURI: "http://x/cb", State: "s"},
		}
		for i := range in {
			c := &in[i]
			a := Auth{AuthURL: c.AuthURL, ClientID: c.ClientID, Scope: c.Scope, Audience: c.Audience, PKCE: c.PKCE}
			out, err := AuthorizeURL(a, map[string]string{}, c.RedirectURI, c.State, c.Verifier)
			c.Out, c.Error = out, errText(err)
		}
		writeAuthFixture(t, "auth-authorize.json", in)
	})

	t.Run("token-request", func(t *testing.T) {
		replies := map[string]struct {
			status int
			body   string
		}{
			"ok":        {200, `{"access_token":"tok-1","token_type":"Bearer","scope":"read","refresh_token":"ref-1","id_token":"idt"}`},
			"form":      {200, "access_token=tok-form&token_type=bearer&scope=read"},
			"denied":    {401, `{"error":"invalid_client","error_description":"bad secret"}`},
			"no-desc":   {400, `{"error":"invalid_grant"}`},
			"plain-500": {500, "boom"},
			"empty":     {200, `{"token_type":"Bearer"}`},
			"garbage":   {200, "<html>nope</html>"},
			"upper":     {200, `{"ACCESS_TOKEN":"tok-up","Token_Type":"bearer","SCOPE":"read"}`},
			"typed":     {200, `{"access_token":"tok-t","scope":5}`},
		}
		var reply string
		var seen tokenSeen
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			_ = r.ParseForm()
			seen = tokenSeen{
				Form:          r.PostForm.Encode(),
				Authorization: r.Header.Get("Authorization"),
				ContentType:   r.Header.Get("Content-Type"),
				Accept:        r.Header.Get("Accept"),
			}
			rep := replies[reply]
			w.WriteHeader(rep.status)
			fmt.Fprint(w, rep.body)
		}))
		defer srv.Close()

		in := []tokenCase{
			{Name: "client credentials, basic auth", Grant: "client_credentials", Reply: "ok", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "s3cret", Scope: "read"}},
			{Name: "client id and secret in the body", Grant: "client_credentials", Reply: "ok", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "s3cret", ClientAuth: "body"}},
			{Name: "public client sends its id in the body", Grant: "password", Reply: "ok", Auth: Auth{GrantType: "password", ClientID: "pub id", Username: "ana", Password: "p&ss="}},
			{Name: "form answer", Grant: "client_credentials", Reply: "form", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "denied", Grant: "client_credentials", Reply: "denied", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "bad"}},
			{Name: "error without description", Grant: "refresh_token", Reply: "no-desc", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "server error, plain body", Grant: "client_credentials", Reply: "plain-500", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "no access_token", Grant: "client_credentials", Reply: "empty", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "answer that is not JSON or form", Grant: "client_credentials", Reply: "garbage", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "authorization code with PKCE", Exchange: true, Reply: "ok", Code: "abc", Verifier: "ver", Redirect: "http://127.0.0.1/cb", Auth: Auth{GrantType: "authorization_code", ClientID: "cid", PKCE: "S256"}},
			{Name: "authorization code without a code", Exchange: true, Reply: "ok", Redirect: "http://127.0.0.1/cb", Auth: Auth{GrantType: "authorization_code", ClientID: "cid"}},
			{Name: "keys match ignoring case", Grant: "client_credentials", Reply: "upper", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
			{Name: "a field of the wrong type", Grant: "client_credentials", Reply: "typed", Auth: Auth{GrantType: "client_credentials", ClientID: "cid", ClientSecret: "x"}},
		}
		for i := range in {
			c := &in[i]
			c.Auth.TokenURL = srv.URL + "/token"
			reply = c.Reply
			seen = tokenSeen{}
			r := &Runner{AllowPrivateNetwork: true}
			var ts *TokenSet
			var err error
			if c.Exchange {
				ts, err = r.ExchangeCode(t.Context(), c.Auth, map[string]string{}, c.Code, c.Verifier, c.Redirect)
			} else {
				form := url.Values{"grant_type": {c.Grant}}
				ts, err = r.requestToken(t.Context(), c.Auth, map[string]string{}, form)
			}
			c.Request = seen
			c.Tokens, c.Error = ts, errText(err)
			// The test server's port changes every run; the fixture names a fixed URL.
			c.Auth.TokenURL = fixtureTokenURL
		}
		writeAuthFixture(t, "auth-token-request.json", in)
	})
}
