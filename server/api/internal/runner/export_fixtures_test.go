package runner

import (
	"bytes"
	"encoding/json"
	"flag"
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
