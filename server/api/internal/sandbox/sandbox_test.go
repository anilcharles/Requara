package sandbox

import (
	"bytes"
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// realLimit gives the test's scripts the 2 s limit the server uses (the
// default; kept so the limit tests say what they rely on).
func realLimit(t *testing.T) {
	t.Helper()
	old := runLimit
	runLimit = timeLimit
	t.Cleanup(func() { runLimit = old })
}

// The server's limit is 2 s.
func TestRealLimit(t *testing.T) {
	realLimit(t)
	if timeLimit != 2*time.Second || runLimit != timeLimit {
		t.Fatalf("scripts get %v (limit %v), want 2s", runLimit, timeLimit)
	}
}

func TestTestsAndEnv(t *testing.T) {
	out, err := Run(context.Background(), `
test("returns 201", () => expect(res.status).toBe(201));
test("is uncaptured", () => expect(res.json.captured).toBe(false));
test("fails", () => expect(res.json.amount).toBe(1));
env.set("charge_id", res.json.id);
console.log("done", 1);
`, Input{
		Request:  Request{Method: "POST", URL: "http://x"},
		Response: &Response{Status: 201, Body: `{"id":"ch_1","captured":false,"amount":4200}`, Time: 12},
		Env:      map[string]string{},
	})
	if err != nil {
		t.Fatal(err)
	}
	if out.Error != "" {
		t.Fatalf("script error: %s", out.Error)
	}
	if len(out.Tests) != 3 || !out.Tests[0].Pass || !out.Tests[1].Pass || out.Tests[2].Pass {
		t.Fatalf("unexpected tests: %+v", out.Tests)
	}
	if out.Env["charge_id"] != "ch_1" {
		t.Fatalf("env not set: %+v", out.Env)
	}
	if len(out.Logs) != 1 || out.Logs[0] != "done 1" {
		t.Fatalf("logs: %+v", out.Logs)
	}
}

func TestPreRequestMutation(t *testing.T) {
	out, err := Run(context.Background(), `req.headers["X-Sig"] = "abc" + env.get("k");`, Input{
		Request: Request{Method: "GET", URL: "http://x"}, Env: map[string]string{"k": "1"},
	})
	if err != nil {
		t.Fatal(err)
	}
	if out.Request.Headers["X-Sig"] != "abc1" {
		t.Fatalf("header not set: %+v", out.Request)
	}
}

func TestInfiniteLoopTimesOut(t *testing.T) {
	realLimit(t)
	start := time.Now()
	out, err := Run(context.Background(), `while (true) {}`, Input{})
	if err != nil {
		t.Fatal(err)
	}
	if out.Error != "script timed out after 2s" {
		t.Fatalf("expected the timeout error, got %q", out.Error)
	}
	// The loop is stopped by the limit, not by something earlier.
	if d := time.Since(start); d < timeLimit {
		t.Fatalf("stopped after %v, before the %v limit", d, timeLimit)
	}
}

func TestMemoryLimit(t *testing.T) {
	realLimit(t)
	for _, script := range []string{
		// Many allocations, each far below the limit: the total must be capped.
		`const a = []; let s = "x"; while (true) { s += s; a.push(s); }`,
		`const a = []; while (true) a.push(new ArrayBuffer(4 << 20));`,
		// One allocation above the limit.
		`new ArrayBuffer(64 << 20);`,
	} {
		start := time.Now()
		out, err := Run(context.Background(), script, Input{})
		if err != nil {
			t.Fatal(err)
		}
		if out.Error != "out of memory" {
			t.Fatalf("%s: want the QuickJS out-of-memory error, got %q", script, out.Error)
		}
		// Well before the time limit, so this is not the timeout firing.
		if d := time.Since(start); d > timeLimit/2 {
			t.Fatalf("%s: stopped after %v", script, d)
		}
	}
}

// Scripts may still use most of the memory they are promised.
func TestMemoryBelowLimit(t *testing.T) {
	realLimit(t)
	out, err := Run(context.Background(), `const a = []; for (let i = 0; i < 6; i++) a.push(new ArrayBuffer(4 << 20)); console.log(a.length)`, Input{})
	if err != nil {
		t.Fatal(err)
	}
	if out.Error != "" || len(out.Logs) != 1 || out.Logs[0] != "6" {
		t.Fatalf("24 MB should fit: error %q, logs %q", out.Error, out.Logs)
	}
}

// qjs.wasm must be the exact module the qjs Go package was built for.
func TestWasmMatchesModule(t *testing.T) {
	dir, err := exec.Command("go", "list", "-m", "-f", "{{.Dir}}", "github.com/fastschema/qjs").Output()
	if err != nil {
		t.Skipf("go list: %v", err)
	}
	want, err := os.ReadFile(filepath.Join(strings.TrimSpace(string(dir)), "qjs.wasm"))
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(qjsWasm, want) {
		t.Fatal("internal/sandbox/qjs.wasm differs from the qjs module's; copy it again after upgrading qjs")
	}
}

// Scripts must not see the server's files or the QuickJS std/os modules.
func TestNoFilesystem(t *testing.T) {
	for _, script := range []string{
		`console.log(typeof std, typeof os)`,
		`console.log(String(globalThis.std && std.loadFile('/sandbox.go')))`,
	} {
		out, err := Run(context.Background(), script, Input{})
		if err != nil {
			t.Fatal(err)
		}
		for _, l := range out.Logs {
			if strings.Contains(l, "package sandbox") || strings.Contains(l, "object") {
				t.Fatalf("%s: script reached the filesystem: %q", script, out.Logs)
			}
		}
	}
	dir, err := emptyRoot()
	if err != nil {
		t.Fatal(err)
	}
	if entries, _ := os.ReadDir(dir); len(entries) != 0 {
		t.Fatalf("sandbox root %s isn't empty", dir)
	}
}

// Postman scripts run unchanged: pm.*, Chai-style expect and the legacy globals.
func TestPostmanScripts(t *testing.T) {
	in := Input{
		Request:  Request{Method: "GET", URL: "https://x.test/a", Headers: map[string]string{"Accept": "application/json"}},
		Response: &Response{Status: 200, Headers: map[string]string{"content-type": "application/json"}, Body: `{"id":"o1","items":[1,2],"ok":true}`, Time: 42},
		Env:      map[string]string{"base": "https://x.test"},
	}
	out, err := Run(context.Background(), `
pm.test("status", () => pm.response.to.have.status(200));
pm.test("ok", () => pm.response.to.be.ok);
pm.test("json", () => { const b = pm.response.json(); pm.expect(b.id).to.equal("o1"); pm.expect(b.items).to.have.lengthOf(2); pm.expect(b).to.have.property("ok", true); pm.expect(b.items).to.include(2); });
pm.test("header", () => pm.response.to.have.header("Content-Type"));
pm.test("time", () => pm.expect(pm.response.responseTime).to.be.below(1000));
pm.test("not", () => pm.expect(1).to.not.equal(2));
pm.test("fails", () => pm.expect("a").to.be.a("number"));
pm.environment.set("orderId", pm.response.json().id);
pm.collectionVariables.set("seen", pm.variables.get("base"));
tests["legacy"] = responseCode.code === 200;
`, in)
	if err != nil || out.Error != "" {
		t.Fatalf("%v %q", err, out.Error)
	}
	got := map[string]bool{}
	for _, tr := range out.Tests {
		got[tr.Name] = tr.Pass
	}
	for _, name := range []string{"status", "ok", "json", "header", "time", "not", "legacy"} {
		if !got[name] {
			t.Errorf("%s should pass: %+v", name, out.Tests)
		}
	}
	if got["fails"] {
		t.Error("a failing assertion passed")
	}
	if out.Env["orderId"] != "o1" || out.Env["seen"] != "https://x.test" {
		t.Errorf("env: %v", out.Env)
	}
	pre, _ := Run(context.Background(), `pm.request.headers.add({key: "X-Trace", value: pm.variables.replaceIn("{{base}}/t")});`, Input{Request: in.Request, Env: in.Env})
	if pre.Request.Headers["X-Trace"] != "https://x.test/t" {
		t.Errorf("pre-request header: %v", pre.Request.Headers)
	}
}

// coldEnv makes the test binary run only coldRun, in a process where no
// script has run yet, so the QuickJS module is still uncompiled.
const coldEnv = "REQUARA_SANDBOX_COLD"

// The first script in a process must not pay for compiling QuickJS. The
// child gets a limit far below a compile (hundreds of ms) but well above a
// one-line script on a warm module (~10 ms); before the fix it timed out.
func TestColdStartNotChargedToScript(t *testing.T) {
	if os.Getenv(coldEnv) == "1" {
		runLimit = 300 * time.Millisecond
		out, err := Run(context.Background(), `test("ok", () => {});`, Input{})
		if err != nil {
			t.Fatal(err)
		}
		if out.Error != "" || len(out.Tests) != 1 || !out.Tests[0].Pass {
			t.Fatalf("cold run: error %q, tests %+v", out.Error, out.Tests)
		}
		return
	}
	cmd := exec.Command(os.Args[0], "-test.run=^TestColdStartNotChargedToScript$", "-test.count=1")
	cmd.Env = append(os.Environ(), coldEnv+"=1")
	if b, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("cold process failed: %v\n%s", err, b)
	}
}
