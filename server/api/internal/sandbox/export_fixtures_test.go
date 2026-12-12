package sandbox

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"testing"
)

// The fixtures the Rust port of the sandbox is checked against (#801), in
// server/api/rust/fixtures/sandbox: helpers.json (cleanErr, the memory cap of
// the wasm module, the code built for a run) and prelude.js (the JavaScript
// prelude, byte for byte). Regenerate after changing the Go code:
//
//	cd server/api && go test ./internal/sandbox -run TestExportSandboxFixtures -update
//
// Without -update the test fails when the committed files are out of date.
var updateSandboxFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/sandbox")

const sandboxFixtureDir = "../../rust/fixtures/sandbox"

type sbCleanCase struct {
	In  string `json:"in"`
	Out string `json:"out"`
}

type sbWasmCase struct {
	Name   string `json:"name"`
	In     string `json:"in"` // hex
	Pages  uint32 `json:"pages"`
	Out    string `json:"out"`    // hex, for small modules
	SHA256 string `json:"sha256"` // of the output, for qjs.wasm
	Err    string `json:"err"`
}

type sbComposeCase struct {
	Script    string          `json:"script"`
	Input     json.RawMessage `json:"input"`
	InputJSON string          `json:"inputJSON"`
	Code      string          `json:"code"`
}

type sbFixtures struct {
	WasmPages    uint32          `json:"wasmPages"`
	CleanErr     []sbCleanCase   `json:"cleanErr"`
	SetMemoryMax []sbWasmCase    `json:"setMemoryMax"`
	Compose      []sbComposeCase `json:"compose"`
}

func sbSection(id byte, payload []byte) []byte {
	out := []byte{id}
	out = binary.AppendUvarint(out, uint64(len(payload)))
	return append(out, payload...)
}

func sbMemSection(count uint64, flags byte, min uint64, rest ...byte) []byte {
	p := binary.AppendUvarint(nil, count)
	p = append(p, flags)
	p = binary.AppendUvarint(p, min)
	p = append(p, rest...)
	return sbSection(5, p)
}

func sbModule(sections ...[]byte) []byte {
	out := []byte("\x00asm\x01\x00\x00\x00")
	for _, s := range sections {
		out = append(out, s...)
	}
	return out
}

func sbSum(b []byte) string {
	s := sha256.Sum256(b)
	return hex.EncodeToString(s[:])
}

func buildSandboxFixtures(t *testing.T) ([]byte, []byte) {
	var fx sbFixtures
	fx.WasmPages = wasmPages
	for _, in := range []string{
		"", "a ", "\x00asm", "\x7fELF rest of it",
		"x\x00", "\x00", "ab\x00", "first line\nsecond", "\nab",
	} {
		fx.CleanErr = append(fx.CleanErr, sbCleanCase{In: in, Out: cleanErr(errString(in))})
	}
	cases := []struct {
		name string
		mod  []byte
	}{
		{"valid", sbModule(sbMemSection(1, 0, 2))},
		{"flags with a maximum", sbModule(sbMemSection(1, 1, 4, 0x0a))},
		{"minimum above the cap", sbModule(sbMemSection(1, 0, 1000))},
		{"two memories", sbModule(sbMemSection(2, 0, 1))},
		{"unsupported flags", sbModule(sbMemSection(1, 2, 1))},
		{"no memory section", sbModule(sbSection(0, []byte("name")))},
		{"bad magic", []byte("\x7fELF\x01\x00\x00\x00")},
		{"too short", []byte("\x00as")},
		{"section past end", sbModule([]byte{1, 100})},
		{"bad section size", sbModule([]byte{5})},
	}
	for _, c := range cases {
		out, err := setMemoryMax(c.mod, wasmPages)
		wc := sbWasmCase{Name: c.name, In: hex.EncodeToString(c.mod), Pages: wasmPages}
		if err != nil {
			wc.Err = err.Error()
		} else {
			wc.Out = hex.EncodeToString(out)
		}
		fx.SetMemoryMax = append(fx.SetMemoryMax, wc)
	}
	real, err := setMemoryMax(qjsWasm, wasmPages)
	if err != nil {
		t.Fatal(err)
	}
	fx.SetMemoryMax = append(fx.SetMemoryMax, sbWasmCase{Name: "qjs.wasm", In: "", Pages: wasmPages, SHA256: sbSum(real)})

	for _, c := range sbComposeInputs() {
		raw, err := json.Marshal(c.in)
		if err != nil {
			t.Fatal(err)
		}
		code, err := buildCode(c.script, c.in)
		if err != nil {
			t.Fatal(err)
		}
		fx.Compose = append(fx.Compose, sbComposeCase{Script: c.script, Input: raw, InputJSON: string(raw), Code: code})
	}

	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(fx); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes(), []byte(prelude)
}

type sbComposeInput struct {
	script string
	in     Input
}

func sbComposeInputs() []sbComposeInput {
	plain := Input{
		Request: Request{Method: "GET", URL: "https://x.example/a", Headers: map[string]string{}},
		Env:     map[string]string{"b": "2"},
		Info:    Info{RequestName: "r"},
	}
	busy := Input{
		Request:   Request{Method: "POST", URL: "https://h/?a=1&b=<2>", Headers: map[string]string{"X-K": "v\"q"}, Body: "{}"},
		Response:  &Response{Status: 200, Headers: map[string]string{"content-type": "text/plain"}, Body: "ok</p>", Time: 12},
		Env:       map[string]string{"k": "<&>"},
		Scopes:    &Scopes{Globals: map[string]string{"g": "1"}, Collection: map[string]string{}, Environment: map[string]string{"e": "2"}, Data: map[string]string{}},
		Info:      Info{RequestName: "n", RequestID: "id", Iteration: 2},
		Responses: []SubResponse{{Status: 200, StatusText: "OK", Headers: map[string]string{}, Body: "x", Time: 3}},
	}
	return []sbComposeInput{
		{script: "pm.environment.set('a', '1');", in: plain},
		{script: "tests['ok'] = responseCode.code === 200;", in: busy},
	}
}

func errString(s string) error {
	return &sbErr{s}
}

type sbErr struct{ s string }

func (e *sbErr) Error() string { return e.s }

func TestExportSandboxFixtures(t *testing.T) {
	helpers, prel := buildSandboxFixtures(t)
	if *updateSandboxFixtures {
		if err := os.MkdirAll(sandboxFixtureDir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(sandboxFixtureDir, "helpers.json"), helpers, 0o644); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(sandboxFixtureDir, "prelude.js"), prel, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(filepath.Join(sandboxFixtureDir, "helpers.json"))
	if err != nil {
		t.Fatalf("%v (write it with -update)", err)
	}
	if !bytes.Equal(want, helpers) {
		t.Fatal("rust/fixtures/sandbox/helpers.json is out of date: run with -update")
	}
	wantPrelude, err := os.ReadFile(filepath.Join(sandboxFixtureDir, "prelude.js"))
	if err != nil {
		t.Fatalf("%v (write it with -update)", err)
	}
	if !bytes.Equal(wantPrelude, prel) {
		t.Fatal("rust/fixtures/sandbox/prelude.js is out of date: run with -update")
	}
}

// Whole runs, as the Rust engine must reproduce them (#801): the Go output of
// RunWith for a set of scripts, in rust/fixtures/sandbox/runs.json.
type sbRunSpec struct {
	name   string
	script string
	in     Input
	send   bool // true: sbCanned answers pm.sendRequest; false: no sender
}

type sbRunFixture struct {
	Name   string          `json:"name"`
	Script string          `json:"script"`
	Input  json.RawMessage `json:"input"`
	Send   bool            `json:"send"`
	Output json.RawMessage `json:"output"`
}

// sbCanned is the sender both sides use: every pm.sendRequest gets this answer.
func sbCanned(ctx context.Context, r SubRequest) SubResponse {
	return SubResponse{Status: 200, StatusText: "OK", Headers: map[string]string{"content-type": "text/plain"}, Body: "pong", Time: 5}
}

func sbRunSpecs() []sbRunSpec {
	plain := Input{Request: Request{Method: "GET", URL: "https://x.example/a", Headers: map[string]string{}}, Env: map[string]string{"b": "2"}, Info: Info{RequestName: "r"}}
	scoped := Input{
		Request: Request{Method: "POST", URL: "https://x.example/p", Headers: map[string]string{}, Body: "{}"},
		Env:     map[string]string{"e": "1"},
		Scopes:  &Scopes{Globals: map[string]string{"g": "gv"}, Collection: map[string]string{"c": "cv"}, Environment: map[string]string{"e": "1"}, Data: map[string]string{"d": "dv"}},
		Info:    Info{RequestName: "scoped", RequestID: "id-1", Iteration: 1},
	}
	resp := Input{
		Request:  Request{Method: "GET", URL: "https://x.example/r", Headers: map[string]string{}},
		Response: &Response{Status: 201, Headers: map[string]string{"content-type": "application/json"}, Body: `{"id":7,"token":"abcdef123"}`, Time: 40},
		Env:      map[string]string{},
	}
	return []sbRunSpec{
		{name: "set an environment variable", script: `pm.environment.set('a', '1');`, in: plain},
		{name: "tests and expect", script: `tests['ok'] = 1 + 1 === 2;
pm.test('adds', () => pm.expect(2).to.equal(2));
pm.test('fails', () => pm.expect(1).to.equal(2));`, in: resp},
		{name: "a thrown error", script: `throw new Error('boom');`, in: plain},
		{name: "a syntax error", script: `let x = ;`, in: plain},
		{name: "an endless loop times out", script: `while (true) {}`, in: plain},
		{name: "logs and scopes", script: `console.log('hi', 1, {a: 1});
pm.globals.set('g2', 'v');
pm.collectionVariables.set('c2', 'w');
pm.environment.set('e2', 'x');`, in: scoped},
		{name: "pm.sendRequest with a sender", script: `pm.sendRequest('https://x.example/ping', function (err, res) { pm.environment.set('pong', res.text()); pm.test('ok', () => pm.expect(res.code).to.equal(200)); });`, in: plain, send: true},
		{name: "pm.sendRequest without a sender", script: `pm.sendRequest('https://x.example/ping', function () {});`, in: plain},
		{name: "request headers are changed", script: `pm.request.headers.add({key: 'X-A', value: '1'});`, in: plain},
		{name: "an empty script", script: `   `, in: plain},
	}
}

func TestExportSandboxRuns(t *testing.T) {
	var fixtures []sbRunFixture
	for _, s := range sbRunSpecs() {
		in, err := json.Marshal(s.in)
		if err != nil {
			t.Fatal(err)
		}
		var send Sender
		if s.send {
			send = sbCanned
		}
		out, err := RunWith(context.Background(), s.script, s.in, send)
		if err != nil {
			t.Fatal(err)
		}
		for i := range out.Tests {
			out.Tests[i].Ms = 0 // wall-clock time: not part of the fixture
		}
		outJSON, err := json.Marshal(out)
		if err != nil {
			t.Fatal(err)
		}
		fixtures = append(fixtures, sbRunFixture{Name: s.name, Script: s.script, Input: in, Send: s.send, Output: outJSON})
	}
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(fixtures); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(sandboxFixtureDir, "runs.json")
	if *updateSandboxFixtures {
		if err := os.MkdirAll(sandboxFixtureDir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, buf.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("%v (write it with -update)", err)
	}
	if !bytes.Equal(want, buf.Bytes()) {
		t.Fatal("rust/fixtures/sandbox/runs.json is out of date: run with -update")
	}
}
