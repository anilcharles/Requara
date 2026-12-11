package main

import (
	"os"
	"path/filepath"
	"testing"
)

// Writing twice gives the same file: the output is sorted and has no timestamps.
func TestRunIsDeterministicAndChecks(t *testing.T) {
	path := filepath.Join(t.TempDir(), "routes.json")
	if err := run(path, false); err != nil {
		t.Fatal(err)
	}
	first, _ := os.ReadFile(path)
	if err := run(path, true); err != nil {
		t.Fatalf("check after write: %v", err)
	}
	if err := run(path, false); err != nil {
		t.Fatal(err)
	}
	second, _ := os.ReadFile(path)
	if string(first) != string(second) {
		t.Fatal("two runs gave different files")
	}
	if err := os.WriteFile(path, []byte("[]\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := run(path, true); err == nil {
		t.Fatal("check passed on a stale file")
	}
}
