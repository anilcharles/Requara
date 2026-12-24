// Command spec-tools runs the two OpenAPI checks that need vacuum and oasdiff,
// and the SAML sign-in steps, for the server (server/api/rust), which starts it as a child process
// and reads its stdout. These libraries have no Rust counterpart; everything else is in the server.
//
//	spec-tools lint < openapi.yaml        # stdout: the checks.LintReport JSON
//	spec-tools diff < diff-input.json     # stdout: the []checks.Change JSON, or null
//
// diff-input.json is a checks.DiffInput. The saml-* commands are in saml.go.
//
// Errors go to stderr with exit status 1. Nothing else is written to stdout.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"

	"github.com/anilcharles/requara/server/spec-tools/checks"
)

func main() {
	if err := run(os.Args[1:], os.Stdin, os.Stdout); err != nil {
		var refusal *samlError
		if errors.As(err, &refusal) {
			// A SAML refusal is JSON on stderr, so the Rust caller can read its code.
			b, _ := json.Marshal(map[string]string{"code": refusal.Code, "error": refusal.Message})
			fmt.Fprintln(os.Stderr, string(b))
		} else {
			fmt.Fprintln(os.Stderr, "spec-tools:", err)
		}
		os.Exit(1)
	}
}

func run(args []string, stdin io.Reader, stdout io.Writer) error {
	if len(args) != 1 || !knownCommand(args[0]) {
		return errors.New("usage: spec-tools lint|diff|saml-authn|saml-finish|saml-metadata|saml-idp-metadata, reading stdin and writing to stdout")
	}
	in, err := io.ReadAll(stdin)
	if err != nil {
		return fmt.Errorf("read input: %w", err)
	}
	if strings.HasPrefix(args[0], "saml-") {
		return runSAML(args[0], in, stdout)
	}
	if args[0] == "lint" {
		return writeJSON(stdout, checks.Lint(in))
	}
	var req checks.DiffInput
	if err := json.Unmarshal(in, &req); err != nil {
		return fmt.Errorf("diff input: %w", err)
	}
	published, draft, err := req.Load()
	if err != nil {
		return err
	}
	changes, err := checks.Diff(published, draft)
	if err != nil {
		return err
	}
	return writeJSON(stdout, changes)
}

func knownCommand(c string) bool {
	switch c {
	case "lint", "diff", "saml-authn", "saml-finish", "saml-metadata", "saml-idp-metadata":
		return true
	}
	return false
}

// writeJSON encodes the way encoding/json's Marshal does, followed by a newline.
func writeJSON(w io.Writer, v any) error {
	return json.NewEncoder(w).Encode(v)
}
