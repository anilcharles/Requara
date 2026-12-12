package spec

import (
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// TestSpecRefusals writes, with -update, the error text Parse gives for each
// refused document in fixtures/spec/refused (<name>.txt). The Rust parser must
// refuse each one with the same text where a client sees it.
func TestSpecRefusals(t *testing.T) {
	dir := filepath.Join(specFixtureDir, "refused")
	docs, err := filepath.Glob(filepath.Join(dir, "*.yaml"))
	if err != nil {
		t.Fatal(err)
	}
	sort.Strings(docs)
	if len(docs) == 0 {
		t.Fatal("no refused spec fixtures")
	}
	for _, doc := range docs {
		raw, err := os.ReadFile(doc)
		if err != nil {
			t.Fatal(err)
		}
		_, perr := Parse(raw)
		if perr == nil {
			t.Fatalf("%s: Go accepts a document meant to be refused", filepath.Base(doc))
		}
		want := strings.TrimSuffix(doc, ".yaml") + ".txt"
		got := perr.Error()
		if *updateSpecFixtures {
			if err := os.WriteFile(want, []byte(got+"\n"), 0o644); err != nil {
				t.Fatal(err)
			}
			continue
		}
		expected, err := os.ReadFile(want)
		if err != nil {
			t.Fatalf("%s: %v (run with -update)", want, err)
		}
		if strings.TrimSuffix(string(expected), "\n") != got {
			t.Fatalf("%s is out of date (run with -update)", want)
		}
	}
}
