//go:build js && wasm

// Command wasm lints OpenAPI documents and compares them for the web app's personal workspace, in
// the browser. The rest of its engine is Rust (server/api/rust/browser).
//
// It registers requaraChecks.run(name, inputJSON) → Promise<outputJSON>: "lint" takes a document,
// "diff" a checks.DiffInput.
package main

import (
	"encoding/json"
	"fmt"
	"syscall/js"

	"github.com/anilcharles/requara/server/spec-tools/checks"
)

func main() {
	run := js.FuncOf(func(_ js.Value, args []js.Value) any {
		name, input := args[0].String(), args[1].String()
		return newPromise(func() (string, error) {
			out, err := check(name, []byte(input))
			if err != nil {
				return "", err
			}
			b, err := json.Marshal(out)
			return string(b), err
		})
	})
	js.Global().Set("requaraChecks", js.ValueOf(map[string]any{"run": run}))
	js.Global().Call("dispatchEvent", js.Global().Get("Event").New("requara-checks-ready"))
	select {}
}

func check(name string, input []byte) (any, error) {
	switch name {
	case "lint":
		return checks.Lint(input), nil
	case "diff":
		var in checks.DiffInput
		if err := json.Unmarshal(input, &in); err != nil {
			return nil, err
		}
		published, draft, err := in.Load()
		if err != nil {
			return nil, err
		}
		return checks.Diff(published, draft)
	}
	return nil, fmt.Errorf("unknown check %q", name)
}

// newPromise runs fn in a goroutine and settles a JS promise. Errors reject with {status, message}.
func newPromise(fn func() (string, error)) js.Value {
	return js.Global().Get("Promise").New(js.FuncOf(func(_ js.Value, args []js.Value) any {
		resolve, reject := args[0], args[1]
		go func() {
			defer func() {
				if r := recover(); r != nil {
					reject.Invoke(js.ValueOf(map[string]any{"status": 500, "message": fmt.Sprint(r)}))
				}
			}()
			out, err := fn()
			if err != nil {
				reject.Invoke(js.ValueOf(map[string]any{"status": 400, "message": err.Error()}))
				return
			}
			resolve.Invoke(out)
		}()
		return nil
	}))
}
