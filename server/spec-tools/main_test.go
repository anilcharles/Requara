package main

import (
	"bytes"
	"encoding/json"
	"os"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/spec-tools/checks"
)

// The golden files are what the Rust server's tests compare against
// (server/api/rust/tests). Regenerate them only when the output changes on purpose.

func TestLintMatchesTheGoldenFile(t *testing.T) {
	raw, err := os.ReadFile("testdata/payments.yaml")
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := run([]string{"lint"}, bytes.NewReader(raw), &out); err != nil {
		t.Fatal(err)
	}
	want, _ := json.Marshal(checks.Lint(raw))
	if strings.TrimSpace(out.String()) != string(want) {
		t.Fatalf("lint output differs from checks.Lint")
	}
	golden, err := os.ReadFile("testdata/lint.golden.json")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(out.Bytes(), golden) {
		t.Fatalf("lint output differs from testdata/lint.golden.json")
	}
}

func TestDiffMatchesTheGoldenFile(t *testing.T) {
	published, err := os.ReadFile("testdata/diff-published.json")
	if err != nil {
		t.Fatal(err)
	}
	draft, err := os.ReadFile("testdata/diff-draft.json")
	if err != nil {
		t.Fatal(err)
	}
	input, _ := json.Marshal(map[string]json.RawMessage{"published": published, "draft": draft})
	var out bytes.Buffer
	if err := run([]string{"diff"}, bytes.NewReader(input), &out); err != nil {
		t.Fatal(err)
	}
	golden, err := os.ReadFile("testdata/diff.golden.json")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(out.Bytes(), golden) {
		t.Fatalf("diff output differs from testdata/diff.golden.json:\n%s", out.String())
	}
}

func TestDiffWithoutPublishedIsNull(t *testing.T) {
	draft, err := os.ReadFile("testdata/diff-draft.json")
	if err != nil {
		t.Fatal(err)
	}
	input, _ := json.Marshal(map[string]any{"published": nil, "draft": json.RawMessage(draft)})
	var out bytes.Buffer
	if err := run([]string{"diff"}, bytes.NewReader(input), &out); err != nil {
		t.Fatal(err)
	}
	if out.String() != "null\n" {
		t.Fatalf("got %q, want null", out.String())
	}
}

func TestBadInput(t *testing.T) {
	for _, tc := range []struct {
		name string
		args []string
		in   string
	}{
		{"no command", nil, ""},
		{"unknown command", []string{"save"}, ""},
		{"diff not JSON", []string{"diff"}, "{"},
		{"diff without draft", []string{"diff"}, `{"published": null}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var out bytes.Buffer
			if err := run(tc.args, strings.NewReader(tc.in), &out); err == nil {
				t.Fatalf("expected an error, got %q", out.String())
			}
		})
	}
}
