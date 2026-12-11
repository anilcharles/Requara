package jobs

import (
	"encoding/json"
	"flag"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// update writes the fixtures the Rust port is checked against:
//
//	cd server/api && go test ./internal/jobs -run TestExportFixtures -update
var update = flag.Bool("update", false, "write the Rust fixtures under rust/fixtures/jobs")

// fixtureDir is where the Rust tests read the fixtures from.
const fixtureDir = "../../rust/fixtures/jobs"

// TestExportFixtures runs the Go code on fixed inputs and writes what it
// produces, so the Rust code can be checked against the same bytes. It only
// runs with -update.
func TestExportFixtures(t *testing.T) {
	if !*update {
		t.Skip("fixtures are written with -update")
	}
	if err := os.MkdirAll(fixtureDir, 0o755); err != nil {
		t.Fatal(err)
	}

	type envelopeCase struct {
		From string `json:"from"`
		Want string `json:"want"`
	}
	type messageCase struct {
		Name    string `json:"name"`
		From    string `json:"from"`
		To      string `json:"to"`
		Subject string `json:"subject"`
		Body    string `json:"body"`
		Now     string `json:"now"`
		Want    string `json:"want"`
	}
	type publishedCase struct {
		Name    string        `json:"name"`
		Args    PublishedArgs `json:"args"`
		Subject string        `json:"subject"`
		Body    string        `json:"body"`
	}
	type argsCase struct {
		Kind string          `json:"kind"`
		Args json.RawMessage `json:"args"`
	}

	// A fixed time in a zone east of UTC, so the Date header's offset is checked.
	cet := time.FixedZone("CET", 3600)
	now := time.Date(2026, 12, 11, 10, 0, 0, 0, cet)
	mustJSON := func(v any) json.RawMessage {
		b, err := json.Marshal(v)
		if err != nil {
			t.Fatal(err)
		}
		return b
	}

	envelopes := []envelopeCase{
		{From: "Requara <no-reply@requara.test>", Want: "no-reply@requara.test"},
		{From: "no-reply@requara.test", Want: "no-reply@requara.test"},
		{From: "Requara <a@requara.test> spare", Want: "a@requara.test> spare"},
		{From: "<>", Want: ""},
	}
	for i := range envelopes {
		envelopes[i].Want = envelopeFrom(envelopes[i].From)
	}

	messages := []messageCase{
		{Name: "plain", From: "Requara <no-reply@requara.test>", To: "ada@example.test", Subject: "Hello",
			Body: "First line\nSecond line ✓"},
		{Name: "empty body", From: "no-reply@requara.test", To: "ada@example.test", Subject: "", Body: ""},
		{Name: "dot lines", From: "no-reply@requara.test", To: "ada@example.test", Subject: "Dots",
			Body: ".starts with a dot\r\n..\n"},
	}
	for i := range messages {
		messages[i].Now = now.Format(time.RFC3339)
		messages[i].Want = string(message(messages[i].From, messages[i].To, messages[i].Subject, messages[i].Body, now))
	}

	published := []publishedCase{
		{Name: "two changes", Args: PublishedArgs{WorkspaceID: "ws", APIName: "Payments API", Version: "v2.5.0",
			Changes: []string{"Added capture", "New 402 response"}, DocsURL: "https://requara.test/docs/payments"}},
		{Name: "no changes", Args: PublishedArgs{WorkspaceID: "ws", APIName: "Orders", Version: "v1.0.0", DocsURL: "https://requara.test/docs/orders"}},
	}
	for i := range published {
		published[i].Subject = publishedSubject(published[i].Args)
		published[i].Body = publishedBody(published[i].Args)
	}

	args := []argsCase{
		{Kind: EmailArgs{}.Kind(), Args: mustJSON(EmailArgs{To: "ada@example.test", Subject: "Hello", Body: "First line\nSecond line ✓"})},
		{Kind: PublishedArgs{}.Kind(), Args: mustJSON(PublishedArgs{WorkspaceID: "ws", APIName: "Payments API", Version: "v2.5.0",
			Changes: []string{"Added capture"}, DocsURL: "https://requara.test/docs/payments"})},
		{Kind: PublishedArgs{}.Kind(), Args: mustJSON(PublishedArgs{WorkspaceID: "ws", APIName: "Orders", Version: "v1.0.0"})},
	}

	all := map[string]any{
		"envelope_from": envelopes,
		"messages":      messages,
		"published":     published,
		"args":          args,
	}
	b, err := json.MarshalIndent(all, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(fixtureDir, "cases.json"), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}

	// The River migrations the Rust server runs (src/river.rs), copied byte for byte from
	// River's main line: the same files the Go server's migrator runs.
	dir, err := exec.Command("go", "list", "-m", "-f", "{{.Dir}}", "github.com/riverqueue/river/riverdriver/riverpgxv5").Output()
	if err != nil {
		t.Fatalf("go list river: %v", err)
	}
	ups, err := filepath.Glob(filepath.Join(strings.TrimSpace(string(dir)), "migration", "main", "*.up.sql"))
	if err != nil || len(ups) == 0 {
		t.Fatalf("River's main migrations not found: %v", err)
	}
	riverDir := filepath.Join("..", "..", "rust", "river", "migrations")
	if err := os.MkdirAll(riverDir, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, up := range ups {
		sql, err := os.ReadFile(up)
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(riverDir, filepath.Base(up)), sql, 0o644); err != nil {
			t.Fatal(err)
		}
	}
	// The old single-file copy is no longer read by anything.
	_ = os.Remove(filepath.Join(fixtureDir, "river_schema.sql"))
}
