// Command requara-routes writes the list of the server's HTTP routes, from
// the router the server really builds, to rust/parity/routes.json. The Rust
// server is checked against that list (dev/scripts/route_diff.py), and CI
// runs it with -check so a changed route fails until the file is regenerated.
//
// Run from server/api:
//
//	go run ./cmd/requara-routes          # write the file
//	go run ./cmd/requara-routes -check   # exit 1 if the file is out of date
package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"os"

	"github.com/anilcharles/requara/server/api/internal/api"
)

func main() {
	out := flag.String("out", "rust/parity/routes.json", "file to write (relative to server/api)")
	check := flag.Bool("check", false, "compare with the file instead of writing it")
	flag.Parse()
	if err := run(*out, *check); err != nil {
		fmt.Fprintln(os.Stderr, "requara-routes:", err)
		os.Exit(1)
	}
}

func run(path string, check bool) error {
	routes, err := api.RouteList()
	if err != nil {
		return err
	}
	data, err := json.MarshalIndent(routes, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	if !check {
		return os.WriteFile(path, data, 0o644)
	}
	have, err := os.ReadFile(path)
	if err != nil {
		return fmt.Errorf("%s: %w (run go run ./cmd/requara-routes)", path, err)
	}
	if !bytes.Equal(have, data) {
		return fmt.Errorf("%s is out of date: run go run ./cmd/requara-routes and commit the result", path)
	}
	fmt.Printf("%s is up to date (%d routes)\n", path, len(routes))
	return nil
}
