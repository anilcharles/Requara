package api

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"reflect"
	"slices"
	"sort"
	"strconv"
	"strings"

	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
)

// mcpMask replaces a secret value in what an MCP caller gets back.
const mcpMask = "••••••••"

// serveMCP runs a call that comes through MCP (requara-cli mcp). Every JSON
// answer, an error too, has each secret value of the workspace masked in its
// text, wherever it appears: requests, collections, environments, examples,
// monitor runs, sends and History. What is stored and what other clients get
// are not touched; the runner already masks the secrets a send used, for
// every client (issue #363). If the secrets can't be read, the MCP caller gets
// an error rather than an unmasked answer (issue #980).
//
// A change written back from a masked answer would store the mask, so a
// field that holds the mask keeps its stored value when it comes back as it
// was read, and is refused when it was changed (unmaskWrite).
func (s *Server) serveMCP(w http.ResponseWriter, r *http.Request, p *Principal, next http.Handler) {
	buf := &answerBuffer{header: http.Header{}}
	run := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r, ok := s.unmaskWrite(w, r, p); ok {
			next.ServeHTTP(w, r)
		}
	})
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		s.auditMCP(buf, r, p, run)
	} else {
		run.ServeHTTP(buf, r)
	}
	for k, v := range buf.header {
		w.Header()[k] = v
	}
	w.Header().Del("Content-Length")
	status := buf.status
	if status == 0 {
		status = http.StatusOK
	}
	body := buf.body.Bytes()
	if !isJSON(buf.header) || len(bytes.TrimSpace(body)) == 0 {
		w.WriteHeader(status)
		_, _ = w.Write(body)
		return
	}
	secrets, err := s.workspaceSecrets(r.Context(), p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	masked, err := maskJSON(body, secrets)
	if err != nil {
		serverError(w, err)
		return
	}
	w.WriteHeader(status)
	_, _ = w.Write(masked)
}

func isJSON(h http.Header) bool {
	return strings.HasPrefix(strings.ToLower(h.Get("Content-Type")), "application/json")
}

// answerBuffer keeps an answer until it is masked.
type answerBuffer struct {
	header http.Header
	status int
	body   bytes.Buffer
}

func (b *answerBuffer) Header() http.Header { return b.header }

func (b *answerBuffer) WriteHeader(status int) {
	if b.status == 0 {
		b.status = status
	}
}

func (b *answerBuffer) Write(p []byte) (int, error) {
	if b.status == 0 {
		b.status = http.StatusOK
	}
	return b.body.Write(p)
}

// decodeJSON decodes one JSON value, with numbers kept as their text.
func decodeJSON(raw []byte) (any, error) {
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		return nil, err
	}
	if _, err := dec.Token(); err != io.EOF {
		return nil, errors.New("more than one JSON value")
	}
	return v, nil
}

// maskJSON masks the secrets in the text values of a JSON answer. Numbers,
// object keys, ids and timestamps are left as they are, so a secret made of
// digits can't change one, nor break the JSON.
func maskJSON(raw []byte, secrets []string) ([]byte, error) {
	list := maskList(secrets)
	if len(list) == 0 {
		return raw, nil
	}
	v, err := decodeJSON(raw)
	if err != nil {
		return nil, errors.New("mask the answer for MCP: " + err.Error())
	}
	var out bytes.Buffer
	if err := json.NewEncoder(&out).Encode(maskValue(v, "", list)); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

// maskList is the secrets to mask, longer first so one that contains another
// is masked whole. Like the runner, it leaves ones too short to mask without
// noise.
func maskList(secrets []string) []string {
	var list []string
	for _, sec := range secrets {
		if len(sec) >= 4 {
			list = append(list, sec)
		}
	}
	sort.Slice(list, func(i, j int) bool { return len(list[i]) > len(list[j]) })
	return list
}

// unmasked keys hold ids and timestamps, which the server makes.
func unmasked(key string) bool {
	return key == "id" || strings.HasSuffix(key, "Id") || strings.HasSuffix(key, "ID") || strings.HasSuffix(key, "At")
}

func maskValue(v any, key string, list []string) any {
	switch v := v.(type) {
	case string:
		if unmasked(key) {
			return v
		}
		return maskText(v, list)
	case map[string]any:
		for k, x := range v {
			v[k] = maskValue(x, k, list)
		}
	case []any:
		for i, x := range v {
			v[i] = maskValue(x, key, list)
		}
	}
	return v
}

func maskText(s string, list []string) string {
	for _, sec := range list {
		s = strings.ReplaceAll(s, sec, mcpMask)
	}
	return s
}

// unmaskWrite looks at the JSON body of a change made through MCP. A text
// value that holds the mask is put back to the stored value at the same place
// when it is that value masked, which is how it was read; any other value
// with the mask in it is refused, so the mask is never stored in place of a
// secret. The stored values are what GET on the same path answers. ok is false
// when the call was answered here.
func (s *Server) unmaskWrite(w http.ResponseWriter, r *http.Request, p *Principal) (*http.Request, bool) {
	if r.Method == http.MethodGet || r.Method == http.MethodHead || r.Body == nil {
		return r, true
	}
	raw, err := io.ReadAll(io.LimitReader(r.Body, maxRequestBody+1))
	_ = r.Body.Close()
	if err != nil {
		httpError(w, http.StatusBadRequest, "Couldn't read the request body")
		return nil, false
	}
	r.Body = io.NopCloser(bytes.NewReader(raw))
	// Decoded first, so the mask is found however the client wrote it (issue #1031).
	// Only the first value, as decodeBody reads it: what follows it is ignored
	// by the handler, so it must not hide the first from this check.
	var in any
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.UseNumber()
	if err := dec.Decode(&in); err != nil || !holdsMask(in) {
		return r, true // the handler says what is wrong with a body that doesn't decode
	}
	var stored any
	var list []string
	if r.Method == http.MethodPut || r.Method == http.MethodPatch {
		if stored, err = s.storedFor(r); err != nil {
			serverError(w, err)
			return nil, false
		}
		secrets, err := s.workspaceSecrets(r.Context(), p.WorkspaceID)
		if err != nil {
			serverError(w, err)
			return nil, false
		}
		list = maskList(secrets)
	}
	out, where, ok := unmaskValue(in, stored, "", "", list)
	if !ok {
		httpError(w, http.StatusBadRequest, where+" holds "+mcpMask+", which stands for a secret value in what MCP reads. "+
			"Give the value itself, leave the field as it was read, or make this change in the Requara app.")
		return nil, false
	}
	b, err := json.Marshal(out)
	if err != nil {
		serverError(w, err)
		return nil, false
	}
	r.Body = io.NopCloser(bytes.NewReader(b))
	r.ContentLength = int64(len(b))
	r.Header.Set("Content-Length", strconv.Itoa(len(b)))
	return r, true
}

// unmaskValue is unmaskWrite's walk over in, with stored at the same place
// (nil when there is none). where is the path to in; on a refusal it is
// returned to name the value.
func unmaskValue(in, stored any, key, where string, list []string) (any, string, bool) {
	switch v := in.(type) {
	case string:
		if !strings.Contains(v, mcpMask) {
			return v, "", true
		}
		if st, ok := stored.(string); ok && (v == st || (!unmasked(key) && maskText(st, list) == v)) {
			return st, "", true
		}
		if where == "" {
			where = "The body"
		}
		return nil, where, false
	case map[string]any:
		st, _ := stored.(map[string]any)
		for _, k := range sortedKeys(v) {
			out, w, ok := unmaskValue(v[k], st[k], k, joinPath(where, k), list)
			if !ok {
				return nil, w, false
			}
			v[k] = out
		}
	case []any:
		// An item is matched to the stored item it was read from, not to the one at
		// its index: items may have been removed, added or moved. One with the mask
		// in it must be exactly one stored item as MCP read it.
		st, _ := stored.([]any)
		for i, x := range v {
			if !holdsMask(x) {
				continue
			}
			var from []any // the stored items it can be, each once
			for _, sx := range st {
				if reflect.DeepEqual(maskValue(copyJSON(sx), key, list), x) &&
					!slices.ContainsFunc(from, func(f any) bool { return reflect.DeepEqual(f, sx) }) {
					from = append(from, sx)
				}
			}
			if len(from) != 1 {
				return nil, joinPath(where, strconv.Itoa(i)), false
			}
			v[i] = from[0]
		}
	}
	return in, "", true
}

// holdsMask says whether a decoded JSON value has the mask in a text in it.
func holdsMask(v any) bool {
	switch v := v.(type) {
	case string:
		return strings.Contains(v, mcpMask)
	case map[string]any:
		for _, x := range v {
			if holdsMask(x) {
				return true
			}
		}
	case []any:
		for _, x := range v {
			if holdsMask(x) {
				return true
			}
		}
	}
	return false
}

// copyJSON is a deep copy of a decoded JSON value.
func copyJSON(v any) any {
	switch v := v.(type) {
	case map[string]any:
		out := make(map[string]any, len(v))
		for k, x := range v {
			out[k] = copyJSON(x)
		}
		return out
	case []any:
		out := make([]any, len(v))
		for i, x := range v {
			out[i] = copyJSON(x)
		}
		return out
	}
	return v
}

func joinPath(where, k string) string {
	if where == "" {
		return k
	}
	return where + "." + k
}

// storedFor answers GET on r's path as the caller, unmasked: what a PUT or
// PATCH there changes. nil when there is nothing to read there.
func (s *Server) storedFor(r *http.Request) (any, error) {
	// A fresh route context, so the router matches the path again.
	ctx := context.WithValue(r.Context(), chi.RouteCtxKey, (*chi.Context)(nil))
	get, err := http.NewRequestWithContext(ctx, http.MethodGet, r.URL.String(), nil)
	if err != nil {
		return nil, err
	}
	for _, h := range []string{"Authorization", "Cookie", "X-Workspace"} {
		if v := r.Header.Values(h); len(v) > 0 {
			get.Header[h] = v
		}
	}
	get.RemoteAddr = r.RemoteAddr
	buf := &answerBuffer{header: http.Header{}}
	s.routes().ServeHTTP(buf, get)
	if buf.status != http.StatusOK || !isJSON(buf.header) {
		return nil, nil
	}
	v, err := decodeJSON(buf.body.Bytes())
	if err != nil {
		return nil, nil
	}
	return v, nil
}

// workspaceSecrets decrypts every stored secret value in the workspace, in
// every environment, enabled or not.
func (s *Server) workspaceSecrets(ctx context.Context, ws string) ([]string, error) {
	if ws == "" {
		return nil, nil
	}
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
