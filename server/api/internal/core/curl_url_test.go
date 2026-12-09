package core

import "testing"

func TestCurlURLScheme(t *testing.T) {
	cases := []struct{ cmd, want string }{
		{`curl '{{base_url}}/post'`, "{{base_url}}/post"},
		{`curl {{base_url}}/items?page=2`, "{{base_url}}/items"},
		{`curl example.com/x`, "http://example.com/x"},
		{`curl https://api.example.com/v1`, "https://api.example.com/v1"},
	}
	for _, c := range cases {
		r, err := ParseCurl(c.cmd)
		if err != nil {
			t.Fatalf("%s: %v", c.cmd, err)
		}
		if r.URL != c.want {
			t.Errorf("%s: URL = %q, want %q", c.cmd, r.URL, c.want)
		}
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
