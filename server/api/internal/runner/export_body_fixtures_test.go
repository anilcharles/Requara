package runner

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// The fixtures the Rust port of the body, cookie and SSE code is checked against (#817).
// Written by TestBodyFixtures with -update; without -update it fails when the file is stale.
const bodyFixturePath = "../../rust/fixtures/runner/body.json"

type fxMultipart struct {
	Boundary    string            `json:"boundary"`
	Fields      []FormField       `json:"fields"`
	Vars        map[string]string `json:"vars"`
	Body        string            `json:"body"`
	ContentType string            `json:"contentType"`
}

type fxCookieOut struct {
	Domain   string `json:"domain"`
	Path     string `json:"path"`
	Name     string `json:"name"`
	Value    string `json:"value"`
	Secure   bool   `json:"secure"`
	HTTPOnly bool   `json:"httpOnly"`
	Expires  string `json:"expires,omitempty"` // RFC 3339 UTC; only for fixed times
}

type fxResponseCookies struct {
	URL        string        `json:"url"`
	SetCookies []string      `json:"setCookies"`
	Cookies    []fxCookieOut `json:"cookies"`
}

type fxCookieHeader struct {
	URL    string   `json:"url"`
	Stored []Cookie `json:"stored"`
	Out    string   `json:"out"`
}

type fxSSE struct {
	In     string    `json:"in"`
	InB64  string    `json:"inB64"` // the exact bytes: In is JSON, which cannot hold invalid UTF-8
	Ended  string    `json:"ended"`
	Events []fxEvent `json:"events"`
}

type fxEvent struct {
	ID    string `json:"id,omitempty"`
	Event string `json:"event,omitempty"`
	Data  string `json:"data"`
	Retry int    `json:"retry,omitempty"`
}

type fxBody struct {
	SSE             []fxSSE             `json:"sse"`
	Multipart       []fxMultipart       `json:"multipart"`
	CookieHeader    []fxCookieHeader    `json:"cookieHeader"`
	ResponseCookies []fxResponseCookies `json:"responseCookies"`
}

func TestBodyFixtures(t *testing.T) {
	fixed := time.Date(2026, 12, 12, 9, 0, 0, 0, time.UTC)
	var out fxBody

	fields := []FormField{
		{Key: "name", Value: "Ana {{who}}", Type: "text", Enabled: true},
		{Key: "off", Value: "no", Type: "text", Enabled: false},
		{Key: "doc", Value: base64.StdEncoding.EncodeToString([]byte("hi there")), Type: "file", FileName: `a"b\\c.txt`, ContentType: "text/plain", Enabled: true},
		{Key: "raw", Value: base64.StdEncoding.EncodeToString([]byte{0, 1, 2}), Type: "file", Enabled: true},
	}
	vars := map[string]string{"who": "Okafor"}
	body, ct, err := multipartBodyWithBoundary(fields, vars, "fixedboundary")
	if err != nil {
		t.Fatal(err)
	}
	out.Multipart = append(out.Multipart, fxMultipart{Boundary: "fixedboundary", Fields: fields, Vars: vars, Body: string(body), ContentType: ct})

	stored := []Cookie{
		{Domain: "example.com", Path: "/", Name: "a", Value: "1"},
		{Domain: "example.com", Path: "/api", Name: "b", Value: "2", Secure: true},
		{Domain: "sub.example.com", Path: "/", Name: "c", Value: "3"},
		{Domain: "other.com", Path: "/", Name: "d", Value: "4"},
		{Domain: "example.com", Path: "/", Name: "old", Value: "5", Expires: &[]time.Time{fixed.Add(-time.Hour)}[0]},
	}
	// The IPv6, dot-segment, IDN and 127.1 cases compare the raw host and path, as Go does.
	hostStored := []Cookie{
		{Domain: "::1", Path: "/", Name: "v6", Value: "6"},
		{Domain: "example.com", Path: "/api", Name: "api", Value: "7"},
		{Domain: "bücher.example", Path: "/", Name: "idn", Value: "8"},
		{Domain: "127.0.0.1", Path: "/", Name: "loop", Value: "9"},
		{Domain: "istanbul.example", Path: "/", Name: "dotted", Value: "10"},
	}
	for _, u := range []string{"https://example.com/api/x", "http://example.com/", "https://sub.example.com/",
		"http://[::1]:8080/", "http://[::1]/x", "https://example.com/api/../x", "https://bücher.example/",
		"https://xn--bcher-kva.example/", "http://127.1/", "http://127.0.0.1:9000/", "https://İSTANBUL.example/"} {
		parsed, _ := url.Parse(u)
		all := append(append([]Cookie{}, stored...), hostStored...)
		out.CookieHeader = append(out.CookieHeader, fxCookieHeader{URL: u, Stored: all, Out: cookieHeader(all, parsed.String(), fixed)})
	}

	type respCase struct {
		url  string
		sets []string
	}
	respCases := []respCase{
		{"https://example.com/", []string{"sid=abc; Path=/; HttpOnly", "gone=1; Max-Age=0"}},
		{"https://example.com/", []string{"tok=xyz; Domain=.example.com; Secure", "exp=9; Expires=Wed, 01 Jan 2031 00:00:00 GMT; Path=/api"}},
		{"https://example.com/", []string{"d=1; Expires=Wed, 21-Oct-2031 07:28:00 GMT", "p=1; Path=foo", "dom=1; Domain=Example.COM", "dd=1; Domain=..x.com"}},
		{"https://example.com/", []string{"bad name=1", "badv=x\\y", "q=\"quoted\"", "e=1; Expires=bogus", "f=2; Expires=Wed, 21-Oct-2031 07:28:00 GMT; Expires=nope", "n=1; Max-Age=010"}},
		{"http://[::1]:8080/", []string{"v6=1; Path=/"}},
		{"https://bücher.example/a", []string{"idn=1"}},
		{"http://127.1/", []string{"loop=1"}},
	}
	for _, rc := range respCases {
		s := rc.sets
		u, _ := url.Parse(rc.url)
		resp := &http.Response{Header: http.Header{"Set-Cookie": s}, Request: &http.Request{URL: u}}
		var cs []fxCookieOut
		for _, c := range responseCookies(resp) {
			o := fxCookieOut{Domain: c.Domain, Path: c.Path, Name: c.Name, Value: c.Value, Secure: c.Secure, HTTPOnly: c.HTTPOnly}
			if c.Expires != nil && c.Expires.Year() == 1970 {
				o.Expires = c.Expires.UTC().Format(time.RFC3339)
			} else if c.Expires != nil && c.Expires.Year() == 2031 {
				o.Expires = c.Expires.UTC().Format(time.RFC3339)
			}
			cs = append(cs, o)
		}
		out.ResponseCookies = append(out.ResponseCookies, fxResponseCookies{URL: rc.url, SetCookies: s, Cookies: cs})
	}

	for _, in := range []string{
		": comment, ignored\nretry: 1500\n\nid: 1\ndata: {\"delta\":\"Hel\"}\n\nevent: token\ndata: line one\r\ndata: line two\r\n\r\ndata: [DONE]\n\n",
		"data: no newline at the end",
		"id: 7\ndata: a\n\nid\ndata:b\n\nretry: x\ndata: c\n\nid: a\x00b\ndata: d\n\n",
		"event: only\n\n",
		"data: \xff\xfe\xfd\n\n",       // one U+FFFD per invalid byte
		"data: cut \xe2\x82 short\n\n", // a truncated sequence: one U+FFFD per byte
		"event: \xc3\n\ndata: ok\n\n",  // the invalid byte is in the event name
	} {
		_, evs, ended, _ := readEvents(context.Background(), strings.NewReader(in), time.Now())
		f := fxSSE{In: in, InB64: base64.StdEncoding.EncodeToString([]byte(in)), Ended: ended}
		for _, e := range evs {
			f.Events = append(f.Events, fxEvent{ID: e.ID, Event: e.Event, Data: e.Data, Retry: e.Retry})
		}
		out.SSE = append(out.SSE, f)
	}

	got, err := json.MarshalIndent(out, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	got = append(got, '\n')
	if *updateRunnerFixtures {
		if err := os.MkdirAll(filepath.Dir(bodyFixturePath), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(bodyFixturePath, got, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(bodyFixturePath)
	if err != nil || string(want) != string(got) {
		t.Fatalf("%s is out of date: run go test ./internal/runner -run TestBodyFixtures -update", bodyFixturePath)
	}
}
