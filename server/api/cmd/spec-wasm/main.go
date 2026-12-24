//go:build js && wasm

// Command spec-wasm lints OpenAPI documents and finds the changes between two of them for the web
// app's personal workspace, in the browser. The rest of its engine is Rust (rust/browser); these
// two need vacuum and oasdiff, as cmd/spec-tools does for the server.
//
// It registers requaraChecks.call(op, inputJSON) → Promise<outputJSON>.
package main

import (
	"encoding/json"
	"fmt"
	"syscall/js"

	"github.com/anilcharles/requara/server/api/internal/core"
	"github.com/anilcharles/requara/server/api/internal/spec"
	"github.com/getkin/kin-openapi/openapi3"
)

var ops = map[string]func(json.RawMessage) (any, error){"lint": lint, "changes": changes}

func main() {
	call := js.FuncOf(func(_ js.Value, args []js.Value) any {
		op, input := args[0].String(), args[1].String()
		return newPromise(func() (string, error) {
			h, ok := ops[op]
			if !ok {
				return "", fmt.Errorf("unknown operation %q", op)
			}
			out, err := h(json.RawMessage(input))
			if err != nil {
				return "", err
			}
			b, err := json.Marshal(out)
			return string(b), err
		})
	})
	js.Global().Set("requaraChecks", js.ValueOf(map[string]any{"call": call}))
	js.Global().Call("dispatchEvent", js.Global().Get("Event").New("requara-checks-ready"))
	select {}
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

func doc(raw json.RawMessage) (*openapi3.T, error) {
	if len(raw) == 0 || string(raw) == "null" {
		return nil, nil
	}
	return spec.FromJSON(raw)
}

func decode[T any](in json.RawMessage) (T, error) {
	var v T
	err := json.Unmarshal(in, &v)
	return v, err
}

func lint(in json.RawMessage) (any, error) {
	x, err := decode[struct{ Doc json.RawMessage }](in)
	if err != nil {
		return nil, err
	}
	return spec.Lint(x.Doc), nil
}

func changes(in json.RawMessage) (any, error) {
	x, err := decode[struct {
		Draft, Published               json.RawMessage
		PublishedVersion, DraftVersion string
	}](in)
	if err != nil {
		return nil, err
	}
	draft, err := doc(x.Draft)
	if err != nil {
		return nil, err
	}
	pub, err := doc(x.Published)
	if err != nil {
		return nil, err
	}
	cs, from, next, err := core.Changes(draft, pub, x.PublishedVersion, x.DraftVersion)
	if err != nil {
		return nil, err
	}
	breaking := false
	for _, c := range cs {
		breaking = breaking || c.Breaking
	}
	return map[string]any{"from": from, "suggestedVersion": next, "changes": cs, "breaking": breaking}, nil
}
