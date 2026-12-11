// Command spec-tools runs the two OpenAPI checks that need vacuum and oasdiff,
// for the Rust server (server/api/rust), which starts it as a child process
// and reads its stdout. The output is the JSON the Go server gives for the same
// input (spec.Lint and spec.Diff), so the two servers show the same results.
//
//	spec-tools lint < openapi.yaml        # stdout: the spec.LintReport JSON
//	spec-tools diff < diff-input.json     # stdout: the []spec.Change JSON, or null
//
// diff-input.json is {"published": <stored document or null>, "draft": <stored document>},
// where each document is an OpenAPI JSON object, as the store keeps it, loaded with
// spec.FromJSON. YAML is not accepted here: a YAML string inside the JSON would be
// read as a string, not as a document. A published document of null means there is nothing to compare
// with, and the output is null.
//
// Errors go to stderr with exit status 1. Nothing else is written to stdout.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"

	"github.com/getkin/kin-openapi/openapi3"

	"github.com/anilcharles/requara/server/api/internal/spec"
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
		return writeJSON(stdout, spec.Lint(in))
	}
	published, draft, err := decodeDiffInput(in)
	if err != nil {
		return err
	}
	changes, err := spec.Diff(published, draft)
	if err != nil {
		return err
	}
	return writeJSON(stdout, changes)
}

type diffInput struct {
	Published json.RawMessage `json:"published"`
	Draft     json.RawMessage `json:"draft"`
}

func knownCommand(c string) bool {
	switch c {
	case "lint", "diff", "saml-authn", "saml-finish", "saml-metadata", "saml-idp-metadata":
		return true
	}
	return false
}

func decodeDiffInput(in []byte) (*openapi3.T, *openapi3.T, error) {
	var req diffInput
	if err := json.Unmarshal(in, &req); err != nil {
		return nil, nil, fmt.Errorf("diff input: %w", err)
	}
	if len(req.Draft) == 0 || string(bytes.TrimSpace(req.Draft)) == "null" {
		return nil, nil, errors.New("diff input: draft document missing")
	}
	draft, err := spec.FromJSON(req.Draft)
	if err != nil {
		return nil, nil, fmt.Errorf("draft: %w", err)
	}
	if len(req.Published) == 0 || string(bytes.TrimSpace(req.Published)) == "null" {
		return nil, draft, nil
	}
	published, err := spec.FromJSON(req.Published)
	if err != nil {
		return nil, nil, fmt.Errorf("published: %w", err)
	}
	return published, draft, nil
}

// writeJSON encodes the way encoding/json's Marshal does (the Go server's
// output), followed by a newline.
func writeJSON(w io.Writer, v any) error {
	return json.NewEncoder(w).Encode(v)
}
