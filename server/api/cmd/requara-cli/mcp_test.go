package main

import (
	"bufio"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestMCPServer(t *testing.T) {
	var gotClient, gotBody string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotClient = r.Header.Get("X-Requara-Client")
		switch {
		case r.Method == "POST" && r.URL.Path == "/api/requests":
			b, _ := io.ReadAll(r.Body)
			gotBody = string(b)
			w.WriteHeader(http.StatusCreated)
			_, _ = w.Write([]byte(`{"id":"r1","name":"n"}`))
		case r.Method == "DELETE":
			w.WriteHeader(http.StatusForbidden)
			_, _ = w.Write([]byte(`{"error":"This API key doesn't have the scope for this call"}`))
		case r.URL.Path == "/api/environments/e1/variables":
			_, _ = w.Write([]byte(`[{"key":"token","value":"leak","kind":"secret","enabled":true,"hasValue":true}]`))
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()
	c := &client{base: srv.URL, key: "rk_x", clientName: "mcp", http: srv.Client()}

	in := strings.Join([]string{
		`{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}`,
		`{"jsonrpc":"2.0","method":"notifications/initialized"}`,
		`{"jsonrpc":"2.0","id":2,"method":"tools/list"}`,
		`{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_request","arguments":{"name":"n","url":"https://x.test"}}}`,
		`{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"delete_request","arguments":{"id":"r1"}}}`,
		`{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_environment","arguments":{"id":"e1"}}}`,
		`{"jsonrpc":"2.0","id":6,"method":"nope"}`,
		`not json`,
	}, "\n")
	var out strings.Builder
	if err := serveMCP(c, strings.NewReader(in), &out, "test"); err != nil {
		t.Fatal(err)
	}
	var replies []map[string]any
	sc := bufio.NewScanner(strings.NewReader(out.String()))
	for sc.Scan() {
		var m map[string]any
		if err := json.Unmarshal(sc.Bytes(), &m); err != nil {
			t.Fatal(err)
		}
		replies = append(replies, m)
	}
	if len(replies) != 7 { // the notification gets no reply
		t.Fatalf("%d replies: %s", len(replies), out.String())
	}
	result := func(i int) map[string]any { r, _ := replies[i]["result"].(map[string]any); return r }
	if result(0)["protocolVersion"] != "2025-06-18" {
		t.Errorf("initialize = %v", replies[0])
	}
	if tools, _ := result(1)["tools"].([]any); len(tools) < 15 {
		t.Errorf("tools = %d", len(tools))
	}
	if result(2)["isError"] == true || !strings.Contains(gotBody, `"url":"https://x.test"`) {
		t.Errorf("create = %v, body %s", replies[2], gotBody)
	}
	if gotClient != "mcp" {
		t.Errorf("X-Requara-Client = %q", gotClient)
	}
	if r := result(3); r["isError"] != true || !strings.Contains(out.String(), "scope for this call") {
		t.Errorf("delete = %v", replies[3])
	}
	if strings.Contains(out.String(), "leak") {
		t.Error("a secret value reached the MCP client")
	}
	if replies[5]["error"] == nil || replies[6]["error"] == nil {
		t.Errorf("unknown method / bad JSON = %v / %v", replies[5], replies[6])
	}
}

// set_environment_variables sends one PATCH and never a full-list PUT, so a
// concurrent edit to other variables can't be lost.
func TestMCPSetEnvironmentVariablesPatches(t *testing.T) {
	var methods []string
	var body map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		methods = append(methods, r.Method)
		_ = json.NewDecoder(r.Body).Decode(&body)
		_, _ = w.Write([]byte(`[{"key":"a","kind":"default","enabled":true},{"key":"tok","kind":"secret","enabled":true}]`))
	}))
	defer srv.Close()
	c := &client{base: srv.URL, key: "rk_x", clientName: "mcp", http: srv.Client()}
	in := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_environment_variables","arguments":{"id":"e1","set":{"a":1},"secrets":{"tok":"s"},"remove":["old"]}}}`
	var out strings.Builder
	if err := serveMCP(c, strings.NewReader(in), &out, "test"); err != nil {
		t.Fatal(err)
	}
	if strings.Join(methods, ",") != "PATCH" {
		t.Fatalf("methods = %v, want one PATCH", methods)
	}
	set, _ := body["set"].(map[string]any)
	sec, _ := body["secrets"].(map[string]any)
	rm, _ := body["remove"].([]any)
	if set["a"] != "1" || sec["tok"] != "s" || len(rm) != 1 || rm[0] != "old" {
		t.Errorf("body = %v", body)
	}
	if !strings.Contains(out.String(), `\"a\"`) && !strings.Contains(out.String(), `"a"`) {
		t.Errorf("reply = %s", out.String())
	}
}
