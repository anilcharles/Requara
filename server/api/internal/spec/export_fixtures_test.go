package spec

import (
	"bytes"
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// The Rust port (server/api/rust/src/spec) is checked against these fixtures
// (#802). Inputs are the *.yaml files in fixtures/spec/inputs; expected
// outputs are written to fixtures/spec/expected. Regenerate with:
//
//	go test ./internal/spec -run TestSpecFixtures -update
var updateSpecFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/spec/expected")

const specFixtureDir = "../../rust/fixtures/spec"

// specEdit is one edit made the way the editor does it: insert a field,
// SetFields, then MarkNew against the published document.
type specEdit struct {
	Operation      string            `json:"operation"`
	Fields         []Field           `json:"fields"`
	RequestExample string            `json:"requestExample"`
	Samples        map[string]string `json:"samples"`
}

type specFixtureOp struct {
	Key            string            `json:"key"`
	Fields         []Field           `json:"fields"`
	RequestExample string            `json:"requestExample"`
	Responses      []ResponseInfo    `json:"responses"`
	Params         []Param           `json:"params"`
	Samples        map[string]string `json:"samples"`
}

type specFixture struct {
	BaseURL    string          `json:"baseURL"`
	Operations []Operation     `json:"operations"`
	Ops        []specFixtureOp `json:"ops"`
	Edit       *specEdit       `json:"edit,omitempty"`
}

// specEdits says which operation of each input the edit fixture changes,
// where the new field goes in the flat field list, and the field itself.
var specEdits = map[string]struct {
	key string
	at  int
	f   Field
}{
	"payments.yaml": {"POST /v2/charges", 3, Field{Name: "capture", Type: "boolean", Description: "Capture immediately. Defaults to true"}},
	"nested.yaml":   {"POST /orders", 1, Field{Name: "gift_wrap", Type: "boolean"}},
	"refbody.yaml":  {"POST /items", 0, Field{Name: "sku", Type: "string"}},
}

func buildSpecFixture(name string, raw []byte) (specFixture, error) {
	doc, err := Parse(raw)
	if err != nil {
		return specFixture{}, err
	}
	base := BaseURL(doc)
	out := specFixture{BaseURL: base, Operations: Operations(doc)}
	for _, o := range out.Operations {
		op, item, err := Find(doc, o.Key)
		if err != nil {
			return specFixture{}, err
		}
		out.Ops = append(out.Ops, specFixtureOp{
			Key:            o.Key,
			Fields:         Fields(op),
			RequestExample: RequestExample(op),
			Responses:      Responses(op),
			Params:         Params(op, item),
			Samples:        Samples(base, o.Method, o.Path, op),
		})
	}
	if e, ok := specEdits[name]; ok {
		doc, err := Parse(raw)
		if err != nil {
			return specFixture{}, err
		}
		op, _, err := Find(doc, e.key)
		if err != nil {
			return specFixture{}, err
		}
		fields := Fields(op)
		edited := append([]Field{}, fields[:e.at]...)
		edited = append(edited, e.f)
		edited = append(edited, fields[e.at:]...)
		if err := SetFields(op, edited); err != nil {
			return specFixture{}, err
		}
		published, err := Parse(raw)
		if err != nil {
			return specFixture{}, err
		}
		pubOp, _, err := Find(published, e.key)
		if err != nil {
			return specFixture{}, err
		}
		again := Fields(op)
		MarkNew(again, pubOp)
		method, path, _ := SplitKey(e.key)
		out.Edit = &specEdit{
			Operation:      e.key,
			Fields:         again,
			RequestExample: RequestExample(op),
			Samples:        Samples(base, method, path, op),
		}
	}
	return out, nil
}

func encodeSpecFixture(v any) ([]byte, error) {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(v); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

func TestSpecFixtures(t *testing.T) {
	inputs, err := filepath.Glob(filepath.Join(specFixtureDir, "inputs", "*.yaml"))
	if err != nil {
		t.Fatal(err)
	}
	sort.Strings(inputs)
	if len(inputs) == 0 {
		t.Fatal("no spec fixture inputs")
	}
	for _, in := range inputs {
		name := filepath.Base(in)
		t.Run(name, func(t *testing.T) {
			raw, err := os.ReadFile(in)
			if err != nil {
				t.Fatal(err)
			}
			fx, err := buildSpecFixture(name, raw)
			if err != nil {
				t.Fatal(err)
			}
			got, err := encodeSpecFixture(fx)
			if err != nil {
				t.Fatal(err)
			}
			want := filepath.Join(specFixtureDir, "expected", strings.TrimSuffix(name, ".yaml")+".json")
			if *updateSpecFixtures {
				if err := os.MkdirAll(filepath.Dir(want), 0o755); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(want, got, 0o644); err != nil {
					t.Fatal(err)
				}
				return
			}
			expected, err := os.ReadFile(want)
			if err != nil {
				t.Fatalf("%s: %v (run with -update)", want, err)
			}
			if !bytes.Equal(expected, got) {
				t.Fatalf("%s is out of date (run with -update)", want)
			}
		})
	}
}
