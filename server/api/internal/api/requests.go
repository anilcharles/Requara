package api

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/anilcharles/requara/server/api/internal/sandbox"
	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

type requestDoc struct {
	ID           string             `json:"id"`
	APIID        *string            `json:"apiId"`
	CollectionID *string            `json:"collectionId"`
	Kind         string             `json:"kind"` // http | websocket
	Folder       string             `json:"folder"`
	Name         string             `json:"name"`
	Method       string             `json:"method"`
	URL          string             `json:"url"`
	Params       []runner.KV        `json:"params"`
	Headers      []runner.KV        `json:"headers"`
	BodyMode     string             `json:"bodyMode"`
	Body         string             `json:"body"`
	Auth         runner.Auth        `json:"auth"`
	PreScript    string             `json:"preScript"`
	PostScript   string             `json:"postScript"`
	Settings     runner.Settings    `json:"settings"`
	OperationKey string             `json:"operationKey"`
	FormData     []runner.FormField `json:"formData"`
	BodyFile     *runner.File       `json:"bodyFile"`
	Messages     json.RawMessage    `json:"messages"` // WebSocket: saved messages
	UpdatedAt    time.Time          `json:"updatedAt"`
}

const requestCols = `id, api_id, collection_id, kind, folder, name, method, url, params, headers, body_mode, body, auth, pre_script, post_script, settings, operation_key, form_data, body_file, messages, updated_at`

func scanRequest(row pgx.Row) (*requestDoc, error) {
	var d requestDoc
	var params, headers, auth, settings, formData, bodyFile []byte
	err := row.Scan(&d.ID, &d.APIID, &d.CollectionID, &d.Kind, &d.Folder, &d.Name, &d.Method, &d.URL, &params, &headers, &d.BodyMode, &d.Body, &auth,
		&d.PreScript, &d.PostScript, &settings, &d.OperationKey, &formData, &bodyFile, &d.Messages, &d.UpdatedAt)
	if err != nil {
		return nil, err
	}
	_ = json.Unmarshal(formData, &d.FormData)
	if d.FormData == nil {
		d.FormData = []runner.FormField{}
	}
	if string(bodyFile) != "{}" {
		_ = json.Unmarshal(bodyFile, &d.BodyFile)
	}
	_ = json.Unmarshal(params, &d.Params)
	_ = json.Unmarshal(headers, &d.Headers)
	_ = json.Unmarshal(auth, &d.Auth)
	_ = json.Unmarshal(settings, &d.Settings)
	d.Params, d.Headers = nonNil(d.Params), nonNil(d.Headers)
	return &d, nil
}

func nonNil(kv []runner.KV) []runner.KV {
	if kv == nil {
		return []runner.KV{}
	}
	return kv
}

func (s *Server) loadRequest(ctx context.Context, ws, id string) (*requestDoc, error) {
	return scanRequest(s.db.QueryRow(ctx, `SELECT `+requestCols+` FROM requests WHERE workspace_id=$1 AND id::text=$2`, ws, id))
}

// collections returns the sidebar tree: APIs → folders → requests.
func (s *Server) collections(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	rows, err := s.db.Query(r.Context(), `
		SELECT a.id, a.name, a.current_version, a.draft_version, a.status, r.id, r.name, r.method, r.folder, r.operation_key
		FROM apis a LEFT JOIN requests r ON r.api_id = a.id AND r.workspace_id = a.workspace_id
		WHERE a.workspace_id = $1
		ORDER BY a.status = 'deprecated', a.created_at, r.sort, r.name`, p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	defer rows.Close()
	type req struct {
		ID           string `json:"id"`
		Name         string `json:"name"`
		Method       string `json:"method"`
		OperationKey string `json:"operationKey"`
	}
	type folder struct {
		Name     string `json:"name"`
		Requests []req  `json:"requests"`
	}
	type coll struct {
		ID      string    `json:"id"`
		Kind    string    `json:"kind"` // api | collection | scratch
		Name    string    `json:"name"`
		Version string    `json:"version"`
		Status  string    `json:"status"`
		Folders []*folder `json:"folders"`
	}
	out := []*coll{}
	byID := map[string]*coll{}
	for rows.Next() {
		var aid, aname, cur, draft, status string
		var rid, rname, rmethod, rfolder, rop *string
		if err := rows.Scan(&aid, &aname, &cur, &draft, &status, &rid, &rname, &rmethod, &rfolder, &rop); err != nil {
			serverError(w, err)
			return
		}
		c := byID[aid]
		if c == nil {
			v := cur
			if v == "" {
				v = draft
			}
			c = &coll{ID: aid, Kind: "api", Name: aname, Version: majorVersion(v), Status: status, Folders: []*folder{}}
			byID[aid] = c
			out = append(out, c)
		}
		if rid == nil {
			continue
		}
		var f *folder
		for _, x := range c.Folders {
			if x.Name == *rfolder {
				f = x
			}
		}
		if f == nil {
			f = &folder{Name: *rfolder}
			c.Folders = append(c.Folders, f)
		}
		f.Requests = append(f.Requests, req{ID: *rid, Name: *rname, Method: *rmethod, OperationKey: *rop})
	}
	if err := rows.Err(); err != nil {
		serverError(w, err)
		return
	}

	// Collections people made or imported.
	crows, err := s.db.Query(r.Context(), `
		SELECT c.id::text, c.name, r.id::text, r.name, r.method, r.folder, r.kind
		FROM collections c LEFT JOIN requests r ON r.collection_id = c.id AND r.workspace_id = c.workspace_id
		WHERE c.workspace_id = $1 AND c.api_id IS NULL
		ORDER BY c.sort, c.created_at, r.sort, r.created_at`, p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	for crows.Next() {
		var cid, cname string
		var rid, rname, rmethod, rfolder, rkind *string
		if err := crows.Scan(&cid, &cname, &rid, &rname, &rmethod, &rfolder, &rkind); err != nil {
			crows.Close()
			serverError(w, err)
			return
		}
		c := byID[cid]
		if c == nil {
			c = &coll{ID: cid, Kind: "collection", Name: cname, Status: "draft", Folders: []*folder{}}
			byID[cid] = c
			out = append(out, c)
		}
		if rid == nil {
			continue
		}
		var f *folder
		for _, x := range c.Folders {
			if x.Name == *rfolder {
				f = x
			}
		}
		if f == nil {
			f = &folder{Name: *rfolder}
			c.Folders = append(c.Folders, f)
		}
		m := *rmethod
		if *rkind == "websocket" {
			m = "WS"
		}
		f.Requests = append(f.Requests, req{ID: *rid, Name: *rname, Method: m})
	}
	crows.Close()

	// Requests made with "+" in the editor belong to no API or collection; list them under "Scratch".
	loose, err := s.db.Query(r.Context(), `
		SELECT id, name, CASE WHEN kind = 'websocket' THEN 'WS' ELSE method END, folder FROM requests
		WHERE workspace_id = $1 AND api_id IS NULL AND collection_id IS NULL ORDER BY folder, sort, created_at`, p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	defer loose.Close()
	scratch := &coll{ID: "scratch", Kind: "scratch", Name: "Scratch", Status: "draft", Folders: []*folder{}}
	for loose.Next() {
		var x req
		var fname string
		if err := loose.Scan(&x.ID, &x.Name, &x.Method, &fname); err != nil {
			serverError(w, err)
			return
		}
		if fname == "Scratch" {
			fname = "" // already the collection's name
		}
		var f *folder
		for _, y := range scratch.Folders {
			if y.Name == fname {
				f = y
			}
		}
		if f == nil {
			f = &folder{Name: fname}
			scratch.Folders = append(scratch.Folders, f)
		}
		f.Requests = append(f.Requests, x)
	}
	if len(scratch.Folders) > 0 {
		out = append(out, scratch)
	}
	writeJSON(w, http.StatusOK, out)
}

func majorVersion(v string) string {
	v = strings.TrimPrefix(v, "v")
	if i := strings.Index(v, "."); i > 0 {
		v = v[:i]
	}
	if v == "" {
		return ""
	}
	return "v" + v
}

func (s *Server) getRequest(w http.ResponseWriter, r *http.Request) {
	d, err := s.loadRequest(r.Context(), principal(r).WorkspaceID, chi.URLParam(r, "id"))
	if notFound(err) {
		httpError(w, http.StatusNotFound, "Request not found")
		return
	}
	if err != nil {
		serverError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, d)
}

func marshalRequest(in *requestDoc) (params, headers, auth, settings []byte) {
	params, _ = json.Marshal(nonNil(in.Params))
	headers, _ = json.Marshal(nonNil(in.Headers))
	auth, _ = json.Marshal(in.Auth)
	settings, _ = json.Marshal(in.Settings)
	return
}

// marshalExtras encodes multipart fields, the binary body and WebSocket messages.
func marshalExtras(in *requestDoc) (formData, bodyFile, messages []byte) {
	if in.FormData == nil {
		in.FormData = []runner.FormField{}
	}
	formData, _ = json.Marshal(in.FormData)
	bodyFile = []byte("{}")
	if in.BodyFile != nil {
		bodyFile, _ = json.Marshal(in.BodyFile)
	}
	messages = in.Messages
	if len(messages) == 0 || string(messages) == "null" {
		messages = []byte("[]")
	}
	return
}

const maxRequestFile = 10 << 20 // base64 data in form fields and binary bodies

// maxRequestBody caps the JSON body of the endpoints that take a request with
// its files: 10 MB of files is 14 MB of base64, and the rest of the request
// (URL, headers, body, scripts) needs room next to it.
const maxRequestBody = 16 << 20

const filesTooBig = "Files in a request can be up to 10 MB in total"

// base64Bytes is the number of bytes s decodes to, with or without padding.
// The web sends each file as padded base64 without a data: prefix.
func base64Bytes(s string) int {
	n := len(s) / 4 * 3
	switch rest := len(s) % 4; {
	case rest > 0: // unpadded
		n += rest * 3 / 4
	case strings.HasSuffix(s, "=="):
		n -= 2
	case strings.HasSuffix(s, "="):
		n--
	}
	return n
}

// requestTooBig counts the bytes of the files, not their base64 length: each
// file is padded on its own, so the base64 of 10 MB has no single length.
func requestTooBig(in *requestDoc) bool {
	n := 0
	for _, f := range in.FormData {
		n += base64Bytes(f.Value)
	}
	if in.BodyFile != nil {
		n += base64Bytes(in.BodyFile.Data)
	}
	return n > maxRequestFile
}

func (s *Server) createRequest(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var in requestDoc
	if !readJSONLimit(w, r, &in, maxRequestBody) {
		return
	}
	if in.Name == "" {
		in.Name = "Untitled request"
	}
	if in.Method == "" {
		in.Method = "GET"
	}
	if in.BodyMode == "" {
		in.BodyMode = "none"
	}
	if in.Auth.Type == "" {
		in.Auth.Type = "inherit"
	}
	if in.Kind != "websocket" {
		in.Kind = "http"
	}
	if requestTooBig(&in) {
		httpError(w, http.StatusRequestEntityTooLarge, filesTooBig)
		return
	}
	if in.CollectionID != nil && !s.collectionInWorkspace(r.Context(), p.WorkspaceID, *in.CollectionID) {
		httpError(w, http.StatusBadRequest, "Collection not found")
		return
	}
	if in.APIID != nil && !s.apiInWorkspace(r.Context(), p.WorkspaceID, *in.APIID) {
		httpError(w, http.StatusBadRequest, "API not found")
		return
	}
	params, headers, auth, settings := marshalRequest(&in)
	formData, bodyFile, messages := marshalExtras(&in)
	d, err := scanRequest(s.db.QueryRow(r.Context(), `
		INSERT INTO requests (workspace_id, api_id, collection_id, kind, folder, name, method, url, params, headers, body_mode, body, auth, pre_script, post_script, settings, form_data, body_file, messages, sort)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,
		        COALESCE((SELECT max(sort) + 1 FROM requests WHERE workspace_id = $1 AND collection_id IS NOT DISTINCT FROM $3 AND api_id IS NOT DISTINCT FROM $2), 0))
		RETURNING `+requestCols,
		p.WorkspaceID, in.APIID, in.CollectionID, in.Kind, in.Folder, in.Name, strings.ToUpper(in.Method), in.URL, params, headers, in.BodyMode, in.Body, auth,
		in.PreScript, in.PostScript, settings, formData, bodyFile, messages))
	if err != nil {
		serverError(w, err)
		return
	}
	s.auditWrite(r, p, "request.created", "request", d.ID, d.Name)
	writeJSON(w, http.StatusCreated, d)
}

func (s *Server) updateRequest(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var in requestDoc
	if !readJSONLimit(w, r, &in, maxRequestBody) {
		return
	}
	if requestTooBig(&in) {
		httpError(w, http.StatusRequestEntityTooLarge, filesTooBig)
		return
	}
	params, headers, auth, settings := marshalRequest(&in)
	formData, bodyFile, messages := marshalExtras(&in)
	d, err := scanRequest(s.db.QueryRow(r.Context(), `
		UPDATE requests SET name=$3, method=$4, url=$5, params=$6, headers=$7, body_mode=$8, body=$9, auth=$10,
		       pre_script=$11, post_script=$12, settings=$13, form_data=$14, body_file=$15, messages=$16,
		       folder=COALESCE(NULLIF($17,''), folder), updated_at=now()
		WHERE workspace_id=$1 AND id::text=$2 RETURNING `+requestCols,
		p.WorkspaceID, chi.URLParam(r, "id"), in.Name, strings.ToUpper(in.Method), in.URL, params, headers, in.BodyMode, in.Body, auth,
		in.PreScript, in.PostScript, settings, formData, bodyFile, messages, in.Folder))
	if notFound(err) {
		httpError(w, http.StatusNotFound, "Request not found")
		return
	}
	if err != nil {
		serverError(w, err)
		return
	}
	s.auditWrite(r, p, "request.updated", "request", d.ID, d.Name)
	writeJSON(w, http.StatusOK, d)
}

func (s *Server) deleteRequest(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	tag, err := s.db.Exec(r.Context(), `DELETE FROM requests WHERE workspace_id=$1 AND id::text=$2`, p.WorkspaceID, chi.URLParam(r, "id"))
	if err != nil {
		serverError(w, err)
		return
	}
	if tag.RowsAffected() > 0 {
		s.auditWrite(r, p, "request.deleted", "request", chi.URLParam(r, "id"), "")
	}
	w.WriteHeader(http.StatusNoContent)
}

// ----- send -----

func transitKey(ws string) string { return "ws-" + ws }

// resolveEnv returns the chosen environment, every variable value (globals,
// then the environment's own) and the list of secret values to redact.
// Secrets that can't be decrypted are left out and named in unreadable.
func (s *Server) resolveEnv(ctx context.Context, p *Principal, envID string, collectionVars []runner.KV) (id, name string, vars map[string]string, secrets, unreadable []string, err error) {
	r, err := s.resolveVars(ctx, p, envID, collectionVars)
	if err != nil {
		return "", "", nil, nil, nil, err
	}
	return r.envID, r.envName, r.vars, r.secrets, r.unreadable, nil
}

// resolved is what a send's variables are, each scope apart for scripts.
type resolved struct {
	envID, envName, globalID string
	vars                     map[string]string // what they resolve to
	scopes                   *sandbox.Scopes
	secrets, unreadable      []string
}

func (s *Server) resolveVars(ctx context.Context, p *Principal, envID string, collectionVars []runner.KV) (*resolved, error) {
	id, name, globalID, vars, scopes, secrets, unreadable, err := s.resolveEnvScoped(ctx, p, envID, collectionVars)
	if err != nil {
		return nil, err
	}
	return &resolved{envID: id, envName: name, globalID: globalID, vars: vars, scopes: scopes, secrets: secrets, unreadable: unreadable}, nil
}

func (s *Server) resolveEnvScoped(ctx context.Context, p *Principal, envID string, collectionVars []runner.KV) (id, name, globalID string, vars map[string]string, scopes *sandbox.Scopes, secrets, unreadable []string, err error) {
	scopes = &sandbox.Scopes{Globals: map[string]string{}, Collection: map[string]string{}, Environment: map[string]string{}, Data: map[string]string{}}
	for _, v := range collectionVars {
		if v.Enabled && v.Key != "" {
			scopes.Collection[v.Key] = v.Value
		}
	}
	_ = s.db.QueryRow(ctx, `SELECT id FROM environments WHERE workspace_id=$1 AND is_global ORDER BY sort LIMIT 1`, p.WorkspaceID).Scan(&globalID)
	if envID == "" {
		envID, _ = p.Prefs["activeEnvironmentId"].(string)
	}
	err = s.db.QueryRow(ctx, `
		SELECT id, name FROM environments WHERE workspace_id=$1 AND NOT is_global
		ORDER BY (id::text = $2) DESC, sort LIMIT 1`, p.WorkspaceID, envID).Scan(&id, &name)
	if err != nil && !notFound(err) {
		return
	}
	rows, err := s.db.Query(ctx, `
		SELECT v.key, v.value, v.ciphertext, v.kind, e.is_global
		FROM env_vars v JOIN environments e ON e.id = v.env_id
		WHERE e.workspace_id=$1 AND v.enabled AND (e.is_global OR e.id::text = $2)
		ORDER BY e.is_global DESC, v.sort`, p.WorkspaceID, id)
	if err != nil {
		return
	}
	type row struct {
		key, value, ct, kind string
		global               bool
	}
	all, err := pgx.CollectRows(rows, func(r pgx.CollectableRow) (row, error) {
		var x row
		return x, r.Scan(&x.key, &x.value, &x.ct, &x.kind, &x.global)
	})
	if err != nil {
		return
	}
	var cts []string
	var idx []int
	for i, x := range all {
		if x.kind == "secret" && x.ct != "" {
			cts, idx = append(cts, x.ct), append(idx, i)
		}
	}
	plain, ok, err := s.bao.DecryptBatch(ctx, transitKey(p.WorkspaceID), cts)
	if err != nil {
		return
	}
	skip := map[int]bool{}
	for j, i := range idx {
		if !ok[j] {
			skip[i] = true
			unreadable = append(unreadable, all[i].key)
			continue
		}
		all[i].value = plain[j]
		secrets = append(secrets, plain[j])
	}
	// Postman's order: globals, then the collection's variables, then the environment's.
	vars = map[string]string{}
	collectionDone := false
	for i, x := range all {
		if !x.global && !collectionDone {
			for _, v := range collectionVars {
				if v.Enabled && v.Key != "" {
					vars[v.Key] = v.Value
				}
			}
			collectionDone = true
		}
		if !skip[i] {
			vars[x.key] = x.value
			if x.global {
				scopes.Globals[x.key] = x.value
			} else {
				scopes.Environment[x.key] = x.value
			}
		}
	}
	if !collectionDone {
		for _, v := range collectionVars {
			if v.Enabled && v.Key != "" {
				vars[v.Key] = v.Value
			}
		}
	}
	return
}

func (s *Server) sendRequest(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	ctx := r.Context()
	d, err := s.loadRequest(ctx, p.WorkspaceID, chi.URLParam(r, "id"))
	if notFound(err) {
		httpError(w, http.StatusNotFound, "Request not found")
		return
	}
	if err != nil {
		serverError(w, err)
		return
	}
	var in struct {
		Draft         *requestDoc       `json:"draft"` // unsaved edits from the editor
		EnvironmentID string            `json:"environmentId"`
		Data          map[string]string `json:"data"` // the Collection Runner's iteration data
	}
	// The draft carries the editor's files, like a saved request.
	if r.ContentLength != 0 && !readJSONLimit(w, r, &in, maxRequestBody) {
		return
	}
	if in.Draft != nil && requestTooBig(in.Draft) {
		httpError(w, http.StatusRequestEntityTooLarge, filesTooBig)
		return
	}
	if in.Draft != nil {
		in.Draft.ID, in.Draft.APIID, in.Draft.CollectionID = d.ID, d.APIID, d.CollectionID
		d = in.Draft
	}
	res, envName, historyID, err := s.sendDoc(ctx, p, d, in.EnvironmentID, in.Data)
	if err != nil {
		serverError(w, err)
		return
	}
	s.writeJSONFor(w, r, p, http.StatusOK, map[string]any{"result": res, "historyId": historyID, "environment": envName})
}

// sendDoc sends a request the way its collection and environment say, keeps
// what scripts and cookies changed, and records it in history.
func (s *Server) sendDoc(ctx context.Context, p *Principal, d *requestDoc, envID string, data map[string]string) (*runner.Result, string, string, error) {
	inh := s.inheritFor(ctx, p.WorkspaceID, d)
	rv, err := s.resolveVars(ctx, p, envID, inh.vars)
	if err != nil {
		return nil, "", "", err
	}
	envID, envName, vars, secrets, unreadable := rv.envID, rv.envName, rv.vars, rv.secrets, rv.unreadable
	for k, v := range data {
		vars[k] = v
		rv.scopes.Data[k] = v
	}
	auth := d.Auth
	if auth.Type == "inherit" || auth.Type == "" {
		auth = inh.auth
	}
	if auth.Type == "inherit" || auth.Type == "" {
		auth = runner.Auth{Type: "none"}
		if _, ok := vars["secret_key"]; ok {
			auth = runner.Auth{Type: "bearer", Token: "{{secret_key}}"}
		}
	}
	if d.Settings.TimeoutMs == 0 {
		if t, ok := p.Prefs["defaultTimeoutMs"].(float64); ok {
			d.Settings.TimeoutMs = int(t)
		}
	}
	res := s.runner.Send(ctx, runner.Spec{
		Method: d.Method, URL: d.URL, Params: d.Params, Headers: d.Headers, BodyMode: d.BodyMode, Body: d.Body,
		FormData: d.FormData, BodyFile: d.BodyFile, Cookies: s.loadCookies(ctx, p),
		Auth: auth, PreScript: joinScripts(inh.pre, d.PreScript), PostScript: joinScripts(inh.post, d.PostScript), Settings: d.Settings,
		Scopes: rv.scopes, Info: sandbox.Info{RequestName: d.Name, RequestID: d.ID},
	}, vars, secrets)
	// The cookie jar is per-user state, like History: cookies a send saves
	// are not audited. Deleting cookies through the API is.
	// The jar keeps the real values; res.Cookies has secrets masked.
	if len(res.JarCookies) > 0 && p.UserID != "" {
		s.saveCookies(ctx, p, res.JarCookies)
	}
	if p.CanEdit() {
		// Each scope's changes go where that scope lives. Without a
		// collection or a globals environment, they go to the environment.
		envChanges := res.EnvChanges
		collectionID := ""
		if d.CollectionID != nil {
			collectionID = *d.CollectionID
		} else if d.APIID != nil {
			collectionID = *d.APIID
		}
		var errs []string
		if len(res.CollectionChanges) > 0 {
			if collectionID == "" {
				envChanges = merged(envChanges, res.CollectionChanges)
			} else if err := s.storeCollectionVars(ctx, p, collectionID, res.CollectionChanges); err != nil {
				errs = append(errs, err.Error())
			}
		}
		if len(res.GlobalChanges) > 0 {
			globalID, err := s.globalsEnv(ctx, p.WorkspaceID, rv.globalID)
			if err == nil {
				var applied []string
				applied, err = s.applyScriptVars(ctx, p, globalID, res.GlobalChanges)
				s.auditScriptVars(ctx, p, "environment", globalID, applied, err)
			}
			if err != nil {
				errs = append(errs, err.Error())
			}
		}
		if len(envChanges) > 0 && envID != "" {
			applied, err := s.applyScriptVars(ctx, p, envID, envChanges)
			s.auditScriptVars(ctx, p, "environment", envID, applied, err)
			if err != nil {
				errs = append(errs, err.Error())
			}
		}
		if len(errs) > 0 {
			res.ScriptError = strings.TrimSpace(res.ScriptError + " (couldn't save variables: " + strings.Join(errs, "; ") + ")")
		}
	}
	if len(unreadable) > 0 {
		res.ScriptError = strings.TrimSpace(undecryptableNote(unreadable) + " " + res.ScriptError)
	}
	historyID, err := s.saveHistory(ctx, p, d, envName, res)
	if err != nil {
		return nil, "", "", err
	}
	return res, envName, historyID, nil
}

// undecryptableNote tells the user which secrets a send went without. It
// names only what DecryptBatch can show: the workspace's key isn't in
// OpenBao, or OpenBao answered with an error for that value. Why either
// happened isn't known here, so the note doesn't say.
func undecryptableNote(names []string) string {
	was, them := "they were", "them"
	if len(names) == 1 {
		was, them = "it was", "it"
	}
	return fmt.Sprintf("Couldn't decrypt %s, so %s left out. OpenBao doesn't have this workspace's key, or the key it has can't read what is stored. Re-enter %s in Environments.",
		strings.Join(names, ", "), was, them)
}

// globalsEnv is the workspace's Globals environment, made the first time a
// script sets a global.
func (s *Server) globalsEnv(ctx context.Context, ws, known string) (string, error) {
	if known != "" {
		return known, nil
	}
	var id string
	err := s.db.QueryRow(ctx, `
		INSERT INTO environments (workspace_id, name, color, is_global, sort)
		SELECT $1, 'Globals', '#BFBFBF', true, 1000
		WHERE NOT EXISTS (SELECT 1 FROM environments WHERE workspace_id=$1 AND is_global)
		RETURNING id`, ws).Scan(&id)
	if notFound(err) {
		err = s.db.QueryRow(ctx, `SELECT id FROM environments WHERE workspace_id=$1 AND is_global ORDER BY sort LIMIT 1`, ws).Scan(&id)
	}
	return id, err
}

func merged(a, b map[string]string) map[string]string {
	out := make(map[string]string, len(a)+len(b))
	for k, v := range a {
		out[k] = v
	}
	for k, v := range b {
		out[k] = v
	}
	return out
}

// auditScriptVars records that a send's scripts changed a collection's or
// an environment's variables: the names that were stored, never their
// values. When saving stopped part-way (err), the row's outcome is failure
// and it names what was stored before that. Saving the send to History is
// not audited.
func (s *Server) auditScriptVars(ctx context.Context, p *Principal, target, id string, names []string, err error) {
	if len(names) == 0 {
		return
	}
	e := auditEntry{Action: target + ".variables_set_by_script", TargetType: target, TargetID: id, WorkspaceID: p.WorkspaceID,
		Details: map[string]any{"variables": names}, sideRecord: true}
	if err != nil {
		e.Outcome = "failure"
	}
	s.audit(ctx, nil, p, e)
}

// storeCollectionVars stores a send's pm.collectionVariables changes and
// audits them. A collection (or API) deleted while the request ran is not an
// error: nothing is stored and nothing is audited. On any other error,
// nothing was stored either (one transaction), so nothing is audited.
func (s *Server) storeCollectionVars(ctx context.Context, p *Principal, id string, changes map[string]string) error {
	err := s.applyCollectionVars(ctx, p, id, changes)
	if errors.Is(err, errCollectionGone) {
		return nil
	}
	if err != nil {
		return err
	}
	s.auditScriptVars(ctx, p, "collection", id, sortedKeys(changes), nil)
	return nil
}

// errCollectionGone is returned by applyCollectionVars when the collection
// (or API) was deleted before its variables could be stored. Nothing was
// stored; the send shows no error and writes no audit row.
var errCollectionGone = errors.New("collection deleted")

// applyCollectionVars stores pm.collectionVariables changes in the
// collection's (or API's) variables. The variables are one JSON list, so
// the read, the change and the write happen in one transaction that holds
// the row (SELECT ... FOR UPDATE): two sends at the same time then change
// the list one after the other, and neither loses the other's keys (#386).
func (s *Server) applyCollectionVars(ctx context.Context, p *Principal, id string, changes map[string]string) error {
	c, err := s.loadSettings(ctx, p.WorkspaceID, id)
	if notFound(err) {
		return errCollectionGone
	}
	if err != nil {
		return err
	}
	tx, err := s.db.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx)
	where := `workspace_id=$1 AND id::text=$2`
	if c.Kind == "api" {
		// An API's settings row may not exist yet. Make it first, so there
		// is a row to lock; a send making it at the same time waits here.
		auth, _ := json.Marshal(c.Auth)
		if _, err := tx.Exec(ctx, `
			INSERT INTO collections (workspace_id, api_id, name, description, variables, auth, pre_script, post_script)
			VALUES ($1, $2::uuid, $3, $4, '[]', $5, $6, $7)
			ON CONFLICT (api_id) DO NOTHING`,
			p.WorkspaceID, c.ID, c.Name, c.Description, auth, c.PreScript, c.PostScript); err != nil {
			if isForeignKeyViolation(err) {
				return errCollectionGone // the API was deleted meanwhile
			}
			return err
		}
		where = `workspace_id=$1 AND api_id::text=$2`
	}
	var rowID string
	var raw []byte
	if err := tx.QueryRow(ctx, `SELECT id::text, variables FROM collections WHERE `+where+` FOR UPDATE`, p.WorkspaceID, c.ID).
		Scan(&rowID, &raw); err != nil {
		if notFound(err) {
			return errCollectionGone // deleted after loadSettings
		}
		return err
	}
	vars := []runner.KV{}
	_ = json.Unmarshal(raw, &vars)
	for _, k := range sortedKeys(changes) {
		found := false
		for i := range vars {
			if vars[i].Key == k {
				vars[i].Value, found = changes[k], true
			}
		}
		if !found {
			vars = append(vars, runner.KV{Key: k, Value: changes[k], Enabled: true})
		}
	}
	out, _ := json.Marshal(vars)
	if _, err := tx.Exec(ctx, `UPDATE collections SET variables=$2, updated_at=now() WHERE id=$1::uuid`, rowID, out); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// applyScriptVars stores variables set by scripts (re-encrypting secrets).
// It stops at the first error and returns the names stored before it.
func (s *Server) applyScriptVars(ctx context.Context, p *Principal, envID string, changes map[string]string) ([]string, error) {
	applied := []string{}
	for _, k := range sortedKeys(changes) {
		v := changes[k]
		var kind string
		err := s.db.QueryRow(ctx, `SELECT kind FROM env_vars WHERE env_id=$1 AND key=$2`, envID, k).Scan(&kind)
		switch {
		case notFound(err):
			_, err = s.db.Exec(ctx, `INSERT INTO env_vars (env_id, key, value, kind, sort) VALUES ($1,$2,$3,'script', 1000)`, envID, k, v)
		case err != nil:
		case kind == "secret":
			var ct string
			if ct, err = s.bao.Encrypt(ctx, transitKey(p.WorkspaceID), v); err == nil {
				_, err = s.db.Exec(ctx, `UPDATE env_vars SET ciphertext=$3, updated_at=now() WHERE env_id=$1 AND key=$2`, envID, k, ct)
			}
		default:
			_, err = s.db.Exec(ctx, `UPDATE env_vars SET value=$3, updated_at=now() WHERE env_id=$1 AND key=$2`, envID, k, v)
		}
		if err != nil {
			return applied, err
		}
		applied = append(applied, k)
	}
	return applied, nil
}

const inlineBodyLimit = 64 << 10

// isRequestGone reports whether err is the foreign key violation a history
// insert gets when its request no longer exists. Other errors, other
// foreign keys included, are not this.
func isRequestGone(err error) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "23503" && pgErr.ConstraintName == "history_request_id_fkey"
}

func (s *Server) saveHistory(ctx context.Context, p *Principal, d *requestDoc, envName string, res *runner.Result) (string, error) {
	if !s.settings(ctx).HistoryEnabled {
		return "", nil // an admin turned request history off
	}
	body := res.Body
	if save, ok := p.Prefs["saveResponses"].(bool); ok && !save {
		body = ""
	}
	reqHeaders, _ := json.Marshal(res.ReqHeaders)
	resHeaders, _ := json.Marshal(res.ResHeaders)
	timeline, _ := json.Marshal(res.Timeline)
	tests, _ := json.Marshal(res.Tests)
	inline := body
	if len(body) > inlineBodyLimit {
		inline = ""
	}
	insert := func(requestID any) (string, error) {
		var id string
		err := s.db.QueryRow(ctx, `
			INSERT INTO history (workspace_id, user_id, request_id, api_id, method, url, status, duration_ms, size_bytes, env_name, error,
			                     req_headers, res_headers, res_body, timeline, tests)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16) RETURNING id`,
			p.WorkspaceID, p.UserID, requestID, d.APIID, res.Method, res.URL, res.Status, res.DurationMs, res.SizeBytes, envName, res.Error,
			reqHeaders, resHeaders, inline, timeline, tests).Scan(&id)
		return id, err
	}
	id, err := insert(d.ID)
	if isRequestGone(err) {
		// The request (or its collection) was deleted while the send ran.
		// Keep the entry as if it had been deleted afterwards: ON DELETE SET
		// NULL would have left request_id NULL then, too.
		id, err = insert(nil)
	}
	if err != nil {
		return "", err
	}
	if len(body) > inlineBodyLimit {
		object := "history/" + id
		if err := s.s3.Put(ctx, object, []byte(body), "application/octet-stream"); err == nil {
			_, _ = s.db.Exec(ctx, `UPDATE history SET body_object=$2 WHERE id=$1`, id, object)
		}
	}
	return id, nil
}
