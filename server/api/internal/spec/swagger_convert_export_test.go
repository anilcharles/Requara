package spec

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// The Rust Swagger 2.0 conversion (server/api/rust/src/spec/swagger.rs) must give
// the same OpenAPI 3 document as kin-openapi's openapi2conv (#831). Inputs are
// fixtures/spec/swagger/*.yaml; the converted documents are written to
// fixtures/spec/converted as canonical JSON (keys sorted). Regenerate with:
//
//	go test ./internal/spec -run TestSwaggerConvert -update
func TestSwaggerConvert(t *testing.T) {
	inputs, err := filepath.Glob(filepath.Join(specFixtureDir, "swagger", "*.yaml"))
	if err != nil {
		t.Fatal(err)
	}
	sort.Strings(inputs)
	if len(inputs) == 0 {
		t.Fatal("no swagger conversion inputs")
	}
	for _, in := range inputs {
		name := filepath.Base(in)
		t.Run(name, func(t *testing.T) {
			raw, err := os.ReadFile(in)
			if err != nil {
				t.Fatal(err)
			}
			doc, err := Parse(raw)
			if err != nil {
				t.Fatal(err)
			}
			encoded, err := json.Marshal(doc)
			if err != nil {
				t.Fatal(err)
			}
			var generic any
			if err := json.Unmarshal(encoded, &generic); err != nil {
				t.Fatal(err)
			}
			canonical, err := json.Marshal(generic)
			if err != nil {
				t.Fatal(err)
			}
			got := append(canonical, '\n')
			want := filepath.Join(specFixtureDir, "converted", strings.TrimSuffix(name, ".yaml")+".json")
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
