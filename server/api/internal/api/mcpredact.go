package api

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"sort"

	"github.com/jackc/pgx/v5"
)

// mcpMask replaces a secret value in what an MCP caller gets back.
const mcpMask = "••••••••"

// writeJSONFor writes v like writeJSON, but for a call through MCP it first
// replaces every secret value of the workspace, wherever it appears: request
// and response headers, bodies, logs, cookies, errors. What is stored and what
// the web UI gets are not touched here; the runner already masks the secrets
// a send used, for every client (issue #363). MCP additionally masks every
// secret of the workspace, including ones the send didn't use. If the secrets can't be read, the MCP caller
// gets an error rather than an unredacted answer.
func (s *Server) writeJSONFor(w http.ResponseWriter, r *http.Request, p *Principal, status int, v any) {
	if p.Client != "mcp" {
		writeJSON(w, status, v)
		return
	}
	secrets, err := s.workspaceSecrets(r.Context(), p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	raw, err := json.Marshal(v)
	if err != nil {
		serverError(w, err)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write(append(redactJSON(raw, secrets), '\n'))
}

// redactJSON replaces each secret (as it appears inside a JSON string) in raw.
// Longer secrets go first so one that contains another is masked whole.
func redactJSON(raw []byte, secrets []string) []byte {
	var list [][]byte
	for _, sec := range secrets {
		if len(sec) < 4 {
			continue // like the runner: too short to mask without noise
		}
		enc, err := json.Marshal(sec)
		if err != nil || len(enc) < 2 {
			continue
		}
		list = append(list, enc[1:len(enc)-1])
	}
	sort.Slice(list, func(i, j int) bool { return len(list[i]) > len(list[j]) })
	mask := []byte(mcpMask)
	for _, sec := range list {
		raw = bytes.ReplaceAll(raw, sec, mask)
	}
	return raw
}

// workspaceSecrets decrypts every stored secret value in the workspace, in
// every environment, enabled or not.
func (s *Server) workspaceSecrets(ctx context.Context, ws string) ([]string, error) {
	rows, err := s.db.Query(ctx, `
		SELECT v.ciphertext FROM env_vars v JOIN environments e ON e.id = v.env_id
		WHERE e.workspace_id=$1 AND v.kind='secret' AND v.ciphertext <> ''`, ws)
	if err != nil {
		return nil, err
	}
	cts, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil || len(cts) == 0 {
		return nil, err
	}
	plain, ok, err := s.bao.DecryptBatch(ctx, transitKey(ws), cts)
	if err != nil {
		return nil, err
	}
	var out []string
	for i := range plain {
		if ok[i] {
			out = append(out, plain[i])
		}
	}
	return out, nil
}
