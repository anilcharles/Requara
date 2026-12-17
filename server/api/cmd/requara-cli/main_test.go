package main

import (
	"encoding/json"
	"encoding/xml"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

// server plays the Requara API the CLI talks to.
type server struct {
	*httptest.Server
	mu    sync.Mutex
	calls []string          // "METHOD path"
	heads []http.Header     // one per call
	runIn map[string]any    // the body of the run call
	reply runResponse       // what the run answers
	fail  map[string]string // path -> error message (answers 403)
}

func newServer(t *testing.T) *server {
	s := &server{fail: map[string]string{}}
	s.reply.Passed = 2
	s.reply.DurationMs = 1234
	_ = json.Unmarshal([]byte(`[{"iteration":1,"results":[{"name":"List orders","method":"GET","url":"https://x.test/orders","status":200,"durationMs":12,
		"tests":[{"name":"is 200","pass":true},{"name":"has items","pass":true}]}]}]`), &s.reply.Iterations)
	s.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		s.mu.Lock()
		defer s.mu.Unlock()
		s.calls = append(s.calls, r.Method+" "+r.URL.Path)
		s.heads = append(s.heads, r.Header.Clone())
		w.Header().Set("Content-Type", "application/json")
		if msg, ok := s.fail[r.URL.Path]; ok {
			w.WriteHeader(http.StatusForbidden)
			if msg != "" {
				_ = json.NewEncoder(w).Encode(map[string]string{"error": msg})
			}
			return
		}
		switch r.URL.Path {
		case "/api/collections":
			_, _ = w.Write([]byte(`[{"id":"c-1","kind":"collection","name":"Orders API"},{"id":"scratch","kind":"scratch","name":"Scratch"}]`))
		case "/api/environments":
			_, _ = w.Write([]byte(`{"items":[{"id":"e-1","name":"Staging"},{"id":"e-2","name":"Production"}],"activeId":"e-2"}`))
		case "/api/collections/c-1/run":
			raw, _ := io.ReadAll(r.Body)
			_ = json.Unmarshal(raw, &s.runIn)
			_ = json.NewEncoder(w).Encode(s.reply)
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	t.Cleanup(s.Close)
	return s
}

// cli runs the command with no REQUARA_* settings from the machine, and
// returns what it printed.
func cli(t *testing.T, args ...string) (stdout string, err error) {
	t.Helper()
	for _, k := range []string{"REQUARA_URL", "REQUARA_API_KEY", "REQUARA_WORKSPACE"} {
		if _, set := os.LookupEnv(k); set && os.Getenv(k) != "" && !strings.HasPrefix(os.Getenv(k), "test:") {
			t.Setenv(k, "")
		}
	}
	return capture(t, func() error { return run(args) })
}

func capture(t *testing.T, fn func() error) (string, error) {
	t.Helper()
	r, w, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	old := os.Stdout
	os.Stdout = w
	out := make(chan string)
	go func() { b, _ := io.ReadAll(r); out <- string(b) }()
	runErr := fn()
	os.Stdout = old
	w.Close()
	return <-out, runErr
}

func TestArguments(t *testing.T) {
	s := newServer(t)
	base := []string{"--server", s.URL, "--key", "rk_test"}
	cases := []struct {
		name    string
		args    []string
		wantErr string
	}{
		{"no server or key", []string{"run", "Orders API"}, "set --server and --key"},
		{"no key", []string{"run", "Orders API", "--server", s.URL}, "set --server and --key"},
		{"unknown command", append([]string{"launch"}, base...), `unknown command "launch"`},
		{"unknown flag", append([]string{"run", "--nope"}, base...), "flag provided but not defined"},
		{"iterations is not a number", append([]string{"run", "Orders API", "--iterations", "many"}, base...), "invalid value"},
		{"no collection named", append([]string{"run"}, base...), "name the collection to run"},
		{"two collections named", append([]string{"run", "Orders API", "Scratch"}, base...), "name the collection to run"},
		{"a collection that is not there", append([]string{"run", "Billing"}, base...), `no collection "Billing"`},
		{"an environment that is not there", append([]string{"run", "Orders API", "--env", "QA"}, base...), `no environment "QA"`},
		{"a data file that is not there", append([]string{"run", "Orders API", "--data", filepath.Join(t.TempDir(), "none.csv")}, base...), "no such file"},
	}
	for _, c := range cases {
		_, err := cli(t, c.args...)
		if err == nil || !strings.Contains(err.Error(), c.wantErr) {
			t.Errorf("%s: err = %v, want one containing %q", c.name, err, c.wantErr)
		}
	}
	for _, call := range s.calls {
		if strings.HasSuffix(call, "/run") {
			t.Errorf("a refused command line still ran a collection: %v", s.calls)
		}
	}

	for _, help := range [][]string{nil, {"-h"}, {"--help"}, {"help"}} {
		out, err := cli(t, help...)
		if err != nil || !strings.Contains(out, "requara-cli run <collection>") {
			t.Errorf("%v: err %v, output %q", help, err, out)
		}
	}
}

func TestListCollections(t *testing.T) {
	s := newServer(t)
	out, err := cli(t, "collections", "--server", s.URL+"/", "--key", "rk_test", "--workspace", "ws-9")
	if err != nil {
		t.Fatal(err)
	}
	lines := strings.Split(strings.TrimSpace(out), "\n")
	if len(lines) != 2 || !strings.HasPrefix(lines[0], "c-1") || !strings.HasSuffix(lines[0], "Orders API") || !strings.Contains(lines[1], "scratch") {
		t.Errorf("output:\n%s", out)
	}
	// The trailing slash of --server is dropped; the key and workspace are sent.
	if len(s.calls) != 1 || s.calls[0] != "GET /api/collections" {
		t.Errorf("calls: %v", s.calls)
	}
	if h := s.heads[0]; h.Get("Authorization") != "Bearer rk_test" || h.Get("X-Workspace") != "ws-9" {
		t.Errorf("headers: %v", h)
	}
}

func TestSettingsFromTheEnvironment(t *testing.T) {
	s := newServer(t)
	t.Setenv("REQUARA_URL", "test:"+s.URL) // not a usable URL: the flag must win
	t.Setenv("REQUARA_API_KEY", "test:from-env")
	t.Setenv("REQUARA_WORKSPACE", "test:ws-env")
	if _, err := cli(t, "collections", "--server", s.URL); err != nil {
		t.Fatal(err)
	}
	if h := s.heads[0]; h.Get("Authorization") != "Bearer test:from-env" || h.Get("X-Workspace") != "test:ws-env" {
		t.Errorf("headers: %v", h)
	}
}

func TestRunACollection(t *testing.T) {
	s := newServer(t)
	dir := t.TempDir()
	data := filepath.Join(dir, "users.csv")
	if err := os.WriteFile(data, []byte("name, age\nAda,36\nLin,41\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	report := filepath.Join(dir, "report.json")

	// Flags before and after the collection's name; the name in any case.
	out, err := cli(t, "run", "--env", "staging", "orders api", "--server", s.URL, "--key", "rk_test",
		"--data", data, "--iterations", "2", "--delay", "5", "--reporter", "json", "--out", report)
	if err != nil {
		t.Fatal(err)
	}
	if calls := strings.Join(s.calls, ", "); calls != "GET /api/collections, GET /api/environments, POST /api/collections/c-1/run" {
		t.Errorf("calls: %s", calls)
	}
	if s.runIn["environmentId"] != "e-1" || s.runIn["iterations"] != float64(2) || s.runIn["delayMs"] != float64(5) {
		t.Errorf("run body: %v", s.runIn)
	}
	rows, _ := json.Marshal(s.runIn["data"])
	if string(rows) != `[{"age":"36","name":"Ada"},{"age":"41","name":"Lin"}]` {
		t.Errorf("data rows sent: %s", rows)
	}

	// The report goes to the file, the summary to the terminal.
	raw, err := os.ReadFile(report)
	if err != nil {
		t.Fatal(err)
	}
	var got runResponse
	if err := json.Unmarshal(raw, &got); err != nil || got.Passed != 2 || len(got.Iterations) != 1 || got.Iterations[0].Results[0].Name != "List orders" {
		t.Errorf("report (err %v): %s", err, raw)
	}
	for _, line := range []string{"✓ GET List orders  200  12ms", "    ✓ is 200", "2 passed, 0 failed, 0 errors in 1.2s"} {
		if !strings.Contains(out, line) {
			t.Errorf("the summary lacks %q:\n%s", line, out)
		}
	}
}

func TestRunPassesOnTheServersRefusal(t *testing.T) {
	s := newServer(t)
	s.fail["/api/collections/c-1/run"] = "This API key doesn't have the scope for this call"
	_, err := cli(t, "run", "c-1", "--server", s.URL, "--key", "rk_test")
	if err == nil || err.Error() != "POST /api/collections/c-1/run: This API key doesn't have the scope for this call" {
		t.Errorf("err = %v", err)
	}
	// Without an error message in the body, the status is the message.
	s.fail["/api/collections"] = ""
	_, err = cli(t, "collections", "--server", s.URL, "--key", "rk_test")
	if err == nil || !strings.Contains(err.Error(), "403 Forbidden") {
		t.Errorf("err = %v", err)
	}
	if _, err := cli(t, "collections", "--server", "http://127.0.0.1:1", "--key", "rk_test"); err == nil {
		t.Error("a server that is not there must be an error")
	}
}

// A wrong --workspace is the server's 403: the CLI says so and runs nothing
// (main exits non-zero on any error from run).
func TestAWorkspaceTheKeyIsNotInIsAnError(t *testing.T) {
	s := newServer(t)
	s.fail["/api/collections"] = "You're not a member of that workspace"
	for _, cmd := range [][]string{{"collections"}, {"run", "c-1"}} {
		out, err := cli(t, append(cmd, "--server", s.URL, "--key", "rk_test", "--workspace", "not-mine")...)
		if err == nil || err.Error() != "GET /api/collections: You're not a member of that workspace" {
			t.Errorf("%v: err = %v", cmd, err)
		}
		if out != "" {
			t.Errorf("%v printed %q", cmd, out)
		}
	}
	for _, call := range s.calls {
		if call != "GET /api/collections" {
			t.Errorf("went on to %s after the refusal", call)
		}
	}
}

func TestReadData(t *testing.T) {
	dir := t.TempDir()
	write := func(name, content string) string {
		p := filepath.Join(dir, name)
		if err := os.WriteFile(p, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	got, err := readData(write("ok.csv", "id, name ,extra\n1,\"Ada, L\",x\n2,Lin,y\n"))
	if b, _ := json.Marshal(got); err != nil || string(b) != `[{"extra":"x","id":"1","name":"Ada, L"},{"extra":"y","id":"2","name":"Lin"}]` {
		t.Errorf("csv: %s (err %v)", b, err)
	}
	got, err = readData(write("ok.JSON", `[{"id": 1, "name": "Ada", "tags": ["a"], "on": true, "none": null, "big": 12345678901234567890}]`))
	if b, _ := json.Marshal(got); err != nil || string(b) != `[{"big":"12345678901234567890","id":"1","name":"Ada","none":"null","on":"true","tags":"[\"a\"]"}]` {
		t.Errorf("json: %s (err %v)", b, err)
	}
	for name, content := range map[string]string{
		"header-only.csv": "id,name\n", "empty.csv": "", "ragged.csv": "a,b\n1,2,3\n", "object.json": `{"id": 1}`, "broken.json": `[{`,
	} {
		if _, err := readData(write(name, content)); err == nil {
			t.Errorf("%s: want an error", name)
		}
	}
}

func sample() runResponse {
	var res runResponse
	_ = json.Unmarshal([]byte(`{"passed":1,"failed":1,"errors":1,"durationMs":2500,"iterations":[
	  {"iteration":1,"results":[
	    {"name":"Create <order>","method":"POST","url":"https://x.test/orders","status":201,"durationMs":40,
	     "tests":[{"name":"is 201","pass":true},{"name":"has id","pass":false,"error":"expected undefined to be defined"}]}]},
	  {"iteration":2,"results":[
	    {"name":"Create <order>","method":"POST","url":"https://x.test/orders","status":0,"durationMs":3,"error":"connection refused"}]}]}`), &res)
	return res
}

func TestWriteCLI(t *testing.T) {
	var b strings.Builder
	writeCLI(&b, sample())
	want := `
Iteration 1
✗ POST Create <order>  201  40ms
    ✓ is 201
    ✗ has id: expected undefined to be defined

Iteration 2
✗ POST Create <order>  0  3ms
    error: connection refused

1 passed, 1 failed, 1 errors in 2.5s
`
	if b.String() != want {
		t.Errorf("got:\n%s\nwant:\n%s", b.String(), want)
	}
}

func TestWriteJUnit(t *testing.T) {
	var b strings.Builder
	writeJUnit(&b, "Orders & more", sample())
	out := b.String()
	for _, part := range []string{
		`<?xml version="1.0" encoding="UTF-8"?>`,
		`<testsuite name="Orders &amp; more › Create &lt;order&gt; (iteration 1)" tests="2" failures="1" errors="0" time="0.04">`,
		`<testcase name="is 201" classname="Create &lt;order&gt;" time="0"></testcase>`,
		`<failure message="expected undefined to be defined">expected undefined to be defined</failure>`,
		`<testsuite name="Orders &amp; more › Create &lt;order&gt; (iteration 2)" tests="1" failures="0" errors="1" time="0.003">`,
		`<error message="connection refused">https://x.test/orders</error>`,
	} {
		if !strings.Contains(out, part) {
			t.Errorf("the report lacks %s\n%s", part, out)
		}
	}
	var parsed struct {
		Suites []struct {
			Cases []struct{} `xml:"testcase"`
		} `xml:"testsuite"`
	}
	if err := xmlUnmarshal(out, &parsed); err != nil || len(parsed.Suites) != 2 || len(parsed.Suites[0].Cases) != 2 {
		t.Errorf("not the XML expected (err %v): %+v", err, parsed)
	}
}

func xmlUnmarshal(s string, v any) error { return xml.Unmarshal([]byte(s), v) }
