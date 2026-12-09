package core

import "testing"

func TestCurlURLScheme(t *testing.T) {
	cases := []struct{ cmd, want string }{
		{`curl '{{base_url}}/post'`, "{{base_url}}/post"},
		{`curl {{base_url}}/items?page=2`, "{{base_url}}/items"},
		{`curl example.com/x`, "http://example.com/x"},
		{`curl https://api.example.com/v1`, "https://api.example.com/v1"},
		// url.Parse fails on these; they must not panic and stay as typed.
		{`curl '{{host}}:8080/x'`, "{{host}}:8080/x"},
		{`curl '{{host}}:{{port}}/x'`, "{{host}}:{{port}}/x"},
		{`curl 'https://{{host}}/x'`, "https://{{host}}/x"},
	}
	for _, c := range cases {
		r, err := ParseCurl(c.cmd)
		if err != nil {
			t.Fatalf("%s: %v", c.cmd, err)
		}
		if r.URL != c.want {
			t.Errorf("%s: URL = %q, want %q", c.cmd, r.URL, c.want)
		}
		if r.Name == "" {
			t.Errorf("%s: empty name", c.cmd)
		}
	}
	if r, _ := ParseCurl(`curl '{{host}}:8080/x'`); r.Name != "GET {{host}}:8080/x" {
		t.Errorf("name = %q, want the method and the raw URL", r.Name)
	}
	r, _ := ParseCurl(`curl {{base_url}}/items?page=2`)
	if len(r.Params) != 1 || r.Params[0].Key != "page" || r.Params[0].Value != "2" {
		t.Errorf("params = %+v", r.Params)
	}
}

func TestCurlVariableURLQuery(t *testing.T) {
	type kv struct{ k, v string }
	cases := []struct {
		cmd, url string
		params   []kv
	}{
		{`curl '{{b}}/x?a=1#frag'`, "{{b}}/x#frag", []kv{{"a", "1"}}},
		{`curl '{{b}}/x?'`, "{{b}}/x", nil},
		{`curl '{{b}}/x?a=%20b'`, "{{b}}/x", []kv{{"a", " b"}}},
		{`curl '{{b}}/x?a=1&a=2'`, "{{b}}/x", []kv{{"a", "1"}, {"a", "2"}}},
		{`curl '{{a}}{{b}}/x'`, "{{a}}{{b}}/x", nil},
		{`curl 'https://api.example.com/users/{{p}}/x?a=1'`, "https://api.example.com/users/{{p}}/x", []kv{{"a", "1"}}},
		{`curl '{{base}}/x?a=1'`, "{{base}}/x", []kv{{"a", "1"}}},
		{`curl 'https://example.com/x?a=1&b=2'`, "https://example.com/x", []kv{{"a", "1"}, {"b", "2"}}},
		{`curl 'https://example.com/x?token={{v}}'`, "https://example.com/x", []kv{{"token", "{{v}}"}}},
		{`curl 'https://example.com/{{p}}?a=1#sec'`, "https://example.com/{{p}}#sec", []kv{{"a", "1"}}},
	}
	for _, c := range cases {
		r, err := ParseCurl(c.cmd)
		if err != nil {
			t.Fatalf("%s: %v", c.cmd, err)
		}
		if r.URL != c.url {
			t.Errorf("%s: URL = %q, want %q", c.cmd, r.URL, c.url)
		}
		if len(r.Params) != len(c.params) {
			t.Errorf("%s: params = %+v, want %+v", c.cmd, r.Params, c.params)
			continue
		}
		for i, p := range c.params {
			if r.Params[i].Key != p.k || r.Params[i].Value != p.v {
				t.Errorf("%s: param %d = %+v, want %+v", c.cmd, i, r.Params[i], p)
			}
		}
	}
}

func TestCurlQueryBadEscapeKeepsRaw(t *testing.T) {
	for _, cmd := range []string{
		`curl '{{b}}/x?a=100%'`,
		`curl 'https://example.com/x?a=100%'`,
	} {
		r, err := ParseCurl(cmd)
		if err != nil {
			t.Fatalf("%s: %v", cmd, err)
		}
		if len(r.Params) != 1 || r.Params[0].Key != "a" || r.Params[0].Value != "100%" {
			t.Errorf("%s: params = %+v, want a=100%%", cmd, r.Params)
		}
	}
}
