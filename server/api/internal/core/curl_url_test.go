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
