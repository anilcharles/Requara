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

// callTool calls one tool and returns its text, whether it failed, and the
// requests it made ("METHOD path body"). answers is by "METHOD path".
func callTool(t *testing.T, answers map[string]string, tool, args string) (text string, failed bool, sent []string) {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		sent = append(sent, strings.TrimSpace(r.Method+" "+r.URL.Path+" "+string(b)))
		_, _ = io.WriteString(w, answers[r.Method+" "+r.URL.Path])
	}))
	defer srv.Close()
	c := &client{base: srv.URL, key: "rk_x", clientName: "mcp", http: srv.Client()}
	in := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"` + tool + `","arguments":` + args + `}}`
	var out strings.Builder
	if err := serveMCP(c, strings.NewReader(in), &out, "test"); err != nil {
		t.Fatal(err)
	}
	var reply struct {
		Result struct {
			IsError bool
			Content []struct{ Text string }
		}
	}
	if err := json.Unmarshal([]byte(out.String()), &reply); err != nil || len(reply.Result.Content) != 1 {
		t.Fatalf("%s: err %v, reply %s", tool, err, out.String())
	}
	return reply.Result.Content[0].Text, reply.Result.IsError, sent
}

// Numbers reach the server as they were given, whatever their size (#981).
func TestMCPKeepsNumbers(t *testing.T) {
	for _, c := range []struct{ tool, args, want string }{
		{"set_environment_variables",
			`{"id":"e1","set":{"a":1000000,"b":12345678901234567890,"c":0.1,"d":1.50,"e":true,"f":["x",{"k":1}],"g":"2e3"},"secrets":{"h":1000000},"remove":[1000000,"old"]}`,
			`PATCH /api/environments/e1/variables {"remove":["1000000","old"],"secrets":{"h":"1000000"},"set":{"a":"1000000","b":"12345678901234567890","c":"0.1","d":"1.50","e":"true","f":"[\"x\",{\"k\":1}]","g":"2e3"}}`},
		{"create_request",
			`{"name":"n","settings":{"timeoutMs":1000000,"x":12345678901234567890,"y":1.0}}`,
			`POST /api/requests {"name":"n","settings":{"timeoutMs":1000000,"x":12345678901234567890,"y":1.0}}`},
		{"run_collection",
			`{"id":"c1","iterations":1000000}`,
			`POST /api/collections/c1/run {"environmentId":"","iterations":1000000}`},
	} {
		text, failed, sent := callTool(t, nil, c.tool, c.args)
		if failed || len(sent) != 1 || sent[0] != c.want {
			t.Errorf("%s: sent %v, want %s (answer %s)", c.tool, sent, c.want, text)
		}
	}
}

// update_request and rename_folder write the whole request back: what they
// don't change comes back as it was read (#981).
func TestMCPWritesBackWhatItRead(t *testing.T) {
	answers := map[string]string{
		"GET /api/collections": `[{"id":"c1","name":"C","folders":[{"name":"F","requests":[{"id":"r1"}]}]}]`,
		"GET /api/requests/r1": `{"body":"••••••••","folder":"F","messages":[12345678901234567890,1.0,0.10,1e3],"name":"n"}`,
		"PUT /api/requests/r1": `{}`,
	}
	for _, c := range []struct{ tool, args, want string }{
		{"update_request", `{"id":"r1","changes":{"name":"m","settings":{"x":12345678901234567890,"y":1.0}}}`,
			`{"body":"••••••••","folder":"F","messages":[12345678901234567890,1.0,0.10,1e3],"name":"m","settings":{"x":12345678901234567890,"y":1.0}}`},
		{"rename_folder", `{"collection":"c1","folder":"F","name":"G"}`,
			`{"body":"••••••••","folder":"G","messages":[12345678901234567890,1.0,0.10,1e3],"name":"n"}`},
	} {
		text, failed, sent := callTool(t, answers, c.tool, c.args)
		if failed || len(sent) == 0 || sent[len(sent)-1] != "PUT /api/requests/r1 "+c.want {
			t.Errorf("%s: sent %v, want PUT %s (answer %s)", c.tool, sent, c.want, text)
		}
	}
	if text, _, _ := callTool(t, answers, "get_request", `{"id":"r1"}`); !strings.Contains(text, "12345678901234567890") {
		t.Errorf("get_request shows %s", text)
	}
}

// null is refused, before anything is sent (#981).
func TestMCPRefusesNullVariables(t *testing.T) {
	for args, want := range map[string]string{
		`{"id":"e1","set":{"a":"1","b":null}}`: "set.b: null is not a value",
		`{"id":"e1","secrets":{"b":null}}`:     "secrets.b: null is not a value",
		`{"id":"e1","remove":[null]}`:          "remove: null is not a value",
	} {
		text, failed, sent := callTool(t, nil, "set_environment_variables", args)
		if !failed || !strings.HasPrefix(text, want) || len(sent) != 0 {
			t.Errorf("%s: %q (failed %v), sent %v", args, text, failed, sent)
		}
	}
}
