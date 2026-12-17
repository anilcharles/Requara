package spec

import (
	"bytes"
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gopkg.in/yaml.v3"
)

// What the server stores (ToJSON) and lets people download as YAML (downloadSpec), for the Rust
// port to match byte for byte (src/spec/marshal.rs and src/core/yaml.rs, #783). Regenerate with:
//
//	go test ./internal/spec -run TestMarshalFixtures -update-marshal
var updateMarshal = flag.Bool("update-marshal", false, "rewrite server/api/rust/fixtures/spec/marshalled")

func TestMarshalFixtures(t *testing.T) {
	var inputs []string
	for _, pattern := range []string{"inputs/*.yaml", "swagger/*.yaml", "marshal/*"} {
		found, err := filepath.Glob(filepath.Join(specFixtureDir, pattern))
		if err != nil {
			t.Fatal(err)
		}
		inputs = append(inputs, found...)
	}
	if len(inputs) == 0 {
		t.Fatal("no marshal fixture inputs")
	}
	for _, in := range inputs {
		name := strings.TrimSuffix(filepath.Base(in), filepath.Ext(in))
		t.Run(name, func(t *testing.T) {
			data, err := os.ReadFile(in)
			if err != nil {
				t.Fatal(err)
			}
			doc, err := Parse(data)
			if err != nil {
				t.Fatal(err)
			}
			raw, err := ToJSON(doc)
			if err != nil {
				t.Fatal(err)
			}
			// A draft is loaded again before it is changed or downloaded.
			again, err := FromJSON(raw)
			if err != nil {
				t.Fatal(err)
			}
			if b, _ := ToJSON(again); !bytes.Equal(b, raw) {
				t.Errorf("the stored document changes when it is loaded and saved:\n%s\n%s", raw, b)
			}
			var v any
			if err := json.Unmarshal(raw, &v); err != nil {
				t.Fatal(err)
			}
			out, err := yaml.Marshal(v)
			if err != nil {
				t.Fatal(err)
			}
			for ext, got := range map[string][]byte{".json": append(raw, '\n'), ".yaml": out} {
				path := filepath.Join(specFixtureDir, "marshalled", name+ext)
				if *updateMarshal {
					if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
						t.Fatal(err)
					}
					if err := os.WriteFile(path, got, 0o644); err != nil {
						t.Fatal(err)
					}
					continue
				}
				want, err := os.ReadFile(path)
				if err != nil {
					t.Fatal(err)
				}
				if !bytes.Equal(got, want) {
					t.Errorf("%s is out of date: run with -update-marshal", path)
				}
			}
		})
	}
}
