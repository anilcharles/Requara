package api

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"regexp"
	"strings"
	"time"

	"github.com/anilcharles/requara/server/api/internal/core"
	"github.com/anilcharles/requara/server/api/internal/jobs"
	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/anilcharles/requara/server/api/internal/spec"
	"github.com/getkin/kin-openapi/openapi3"
	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"gopkg.in/yaml.v3"
)

type apiRow struct {
	ID, WorkspaceID, Name, Slug, Description, Owner, Status, BaseURL, CurrentVersion, DraftVersion string
	DraftSpec                                                                                      []byte
	UpdatedAt                                                                                      time.Time
}

func (s *Server) loadAPI(ctx context.Context, ws, id string) (*apiRow, error) {
	var a apiRow
	err := s.db.QueryRow(ctx, `
		SELECT id, workspace_id, name, slug, description, owner, status, base_url, current_version, draft_version, draft_spec, updated_at
		FROM apis WHERE workspace_id=$1 AND id::text=$2`, ws, id).
		Scan(&a.ID, &a.WorkspaceID, &a.Name, &a.Slug, &a.Description, &a.Owner, &a.Status, &a.BaseURL, &a.CurrentVersion, &a.DraftVersion, &a.DraftSpec, &a.UpdatedAt)
	return &a, err
}

// published returns the latest published document, or nil if never published.
func (s *Server) published(ctx context.Context, apiID string) (*openapi3.T, string, error) {
	var raw []byte
	var version string
	err := s.db.QueryRow(ctx, `SELECT spec, version FROM api_versions WHERE api_id=$1 ORDER BY published_at DESC LIMIT 1`, apiID).Scan(&raw, &version)
	if notFound(err) {
		return nil, "", nil
	}
	if err != nil {
		return nil, "", err
	}
	doc, err := spec.FromJSON(raw)
	return doc, version, err
}

func (s *Server) apiOr404(w http.ResponseWriter, r *http.Request) (*apiRow, *openapi3.T, bool) {
	a, err := s.loadAPI(r.Context(), principal(r).WorkspaceID, chi.URLParam(r, "id"))
	if notFound(err) {
		httpError(w, http.StatusNotFound, "API not found")
		return nil, nil, false
	}
	if err != nil {
		serverError(w, err)
		return nil, nil, false
	}
	doc, err := spec.FromJSON(a.DraftSpec)
	if err != nil {
		serverError(w, err)
		return nil, nil, false
	}
	return a, doc, true
}

func countOps(raw []byte) int {
	var d struct {
		Paths map[string]map[string]json.RawMessage `json:"paths"`
	}
	_ = json.Unmarshal(raw, &d)
	n := 0
	for _, item := range d.Paths {
		for m := range item {
			switch strings.ToLower(m) {
			case "get", "post", "put", "patch", "delete", "head", "options":
				n++
			}
		}
	}
	return n
}

// ----- catalog -----

func (s *Server) listAPIs(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	status := r.URL.Query().Get("status")
	rows, err := s.db.Query(r.Context(), `
		SELECT a.id, a.name, a.description, a.status, a.current_version, a.draft_version, a.owner, a.updated_at, a.draft_spec,
		       a.draft_spec IS DISTINCT FROM (SELECT v.spec FROM api_versions v WHERE v.api_id=a.id ORDER BY v.published_at DESC LIMIT 1),
		       COALESCE(m.calls, 0), m.p95, m.err
		FROM apis a
		LEFT JOIN LATERAL (
		  SELECT count(*) AS calls,
		         percentile_cont(0.95) WITHIN GROUP (ORDER BY h.duration_ms) FILTER (WHERE h.status > 0) AS p95,
		         avg(CASE WHEN h.status >= 500 OR h.status = 0 THEN 1.0 ELSE 0.0 END) AS err
		  FROM history h WHERE h.api_id = a.id AND h.created_at > now() - interval '24 hours'
		) m ON true
		WHERE a.workspace_id=$1 AND ($2 = '' OR a.status = $2)
		ORDER BY a.updated_at DESC`, p.WorkspaceID, status)
	if err != nil {
		serverError(w, err)
		return
	}
	type item struct {
		ID              string    `json:"id"`
		Name            string    `json:"name"`
		Description     string    `json:"description"`
		Status          string    `json:"status"`
		Version         string    `json:"version"`
		DraftVersion    string    `json:"draftVersion"`
		Owner           string    `json:"owner"`
		UpdatedAt       time.Time `json:"updatedAt"`
		Endpoints       int       `json:"endpoints"`
		HasDraftChanges bool      `json:"hasDraftChanges"`
		Calls24h        int64     `json:"calls24h"`
		P95Ms           *float64  `json:"p95Ms"`
		ErrorRate       *float64  `json:"errorRate"`
	}
	out, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (item, error) {
		var x item
		var raw []byte
		err := row.Scan(&x.ID, &x.Name, &x.Description, &x.Status, &x.Version, &x.DraftVersion, &x.Owner, &x.UpdatedAt, &raw,
			&x.HasDraftChanges, &x.Calls24h, &x.P95Ms, &x.ErrorRate)
		x.Endpoints = countOps(raw)
		if x.Version == "" {
			x.Version = x.DraftVersion
		}
		return x, err
	})
	if err != nil {
		serverError(w, err)
		return
	}
	var all, published, draft, deprecated int
	_ = s.db.QueryRow(r.Context(), `
		SELECT count(*), count(*) FILTER (WHERE status='published'), count(*) FILTER (WHERE status='draft'),
		       count(*) FILTER (WHERE status='deprecated')
		FROM apis WHERE workspace_id=$1`, p.WorkspaceID).Scan(&all, &published, &draft, &deprecated)
	writeJSON(w, http.StatusOK, map[string]any{"items": out, "counts": map[string]int{
		"all": all, "published": published, "draft": draft, "deprecated": deprecated,
	}})
}

var slugRe = regexp.MustCompile(`[^a-z0-9]+`)

func slugify(s string) string {
	return strings.Trim(slugRe.ReplaceAllString(strings.ToLower(s), "-"), "-")
}

func normalizeVersion(v string) string { return core.NormalizeVersion(v) }

func (s *Server) getAPI(w http.ResponseWriter, r *http.Request) {
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"id": a.ID, "name": a.Name, "slug": a.Slug, "description": a.Description, "status": a.Status,
		"version": a.CurrentVersion, "draftVersion": a.DraftVersion, "baseUrl": spec.BaseURL(doc), "owner": a.Owner,
	})
}

// createAPI makes a blank API or one from the REST resource template.
func (s *Server) createAPI(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var in struct {
		Name, BaseURL, Version, StartFrom, Description string
	}
	if !readJSON(w, r, &in) {
		return
	}
	in.Name = strings.TrimSpace(in.Name)
	if in.Name == "" {
		httpError(w, http.StatusBadRequest, "Give the API a name")
		return
	}
	version := normalizeVersion(in.Version)
	doc := spec.Blank(in.Name, version, strings.TrimSpace(in.BaseURL))
	if in.Description != "" {
		doc.Info.Description = in.Description
	}
	if in.StartFrom == "template" {
		core.AddResourceTemplate(doc)
	}
	id, err := s.saveNewAPI(r.Context(), p, in.Name, in.Description, version, doc)
	if err != nil {
		saveAPIFailed(w, err)
		return
	}
	s.auditWrite(r, p, "api.created", "api", id, in.Name)
	writeJSON(w, http.StatusCreated, map[string]string{"id": id})
}

// specError marks what is wrong with the document itself (a 400); any other
// error from saving an API is the server's own (a 500).
type specError struct{ error }

// saveAPIFailed answers a failed saveNewAPI: 400 for the document, 500 for the rest.
func saveAPIFailed(w http.ResponseWriter, err error) {
	var se specError
	if errors.As(err, &se) {
		httpError(w, http.StatusBadRequest, se.Error())
		return
	}
	serverError(w, err)
}

func (s *Server) saveNewAPI(ctx context.Context, p *Principal, name, description, version string, doc *openapi3.T) (string, error) {
	if err := core.Validate(ctx, doc); err != nil {
		return "", specError{err}
	}
	raw, err := spec.ToJSON(doc)
	if err != nil {
		return "", specError{err}
	}
	if description == "" && doc.Info != nil {
		description = doc.Info.Description
	}
	tx, err := s.db.Begin(ctx)
	if err != nil {
		return "", err
	}
	defer tx.Rollback(ctx)
	slug := slugify(name)
	var n int
	_ = tx.QueryRow(ctx, `SELECT count(*) FROM apis WHERE workspace_id=$1 AND (slug=$2 OR slug LIKE $2 || '-%')`, p.WorkspaceID, slug).Scan(&n)
	if n > 0 {
		slug = fmt.Sprintf("%s-%d", slug, n+1)
	}
	var id string
	if err := tx.QueryRow(ctx, `
		INSERT INTO apis (workspace_id, name, slug, description, owner, base_url, draft_spec, draft_version)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id`,
		p.WorkspaceID, name, slug, core.FirstSentence(description), p.Name, spec.BaseURL(doc), raw, version).Scan(&id); err != nil {
		return "", err
	}
	if err := SyncRequests(ctx, tx, p.WorkspaceID, id, doc, spec.BaseURL(doc)); err != nil {
		return "", err
	}
	return id, tx.Commit(ctx)
}

// SyncRequests creates a saved request for every operation that lacks one.
func SyncRequests(ctx context.Context, tx pgx.Tx, ws, apiID string, doc *openapi3.T, urlPrefix string) error {
	existing := map[string]bool{}
	rows, err := tx.Query(ctx, `SELECT operation_key FROM requests WHERE api_id=$1 AND workspace_id=$2`, apiID, ws)
	if err != nil {
		return err
	}
	keys, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		return err
	}
	for _, k := range keys {
		existing[k] = true
	}
	for _, nr := range core.RequestsFor(doc, existing, urlPrefix) {
		hj, _ := json.Marshal(nr.Headers)
		pj, _ := json.Marshal(nr.Params)
		if _, err := tx.Exec(ctx, `
			INSERT INTO requests (workspace_id, api_id, folder, name, method, url, params, headers, body_mode, body, operation_key, sort)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)`,
			ws, apiID, nr.Folder, nr.Name, nr.Method, nr.URL, pj, hj, nr.BodyMode, nr.Body, nr.OperationKey, nr.Sort); err != nil {
			return err
		}
	}
	return nil
}

// The largest spec file an import takes.
const maxImportFile = 10 << 20

// The largest multipart body an import reads: the file, plus 1 MB for what
// the form adds around it (the boundary lines, the part's headers, and any
// other small fields a client sends along). ParseMultipartForm's own argument
// is only how much it keeps in memory; without this cap it reads a body of any
// size and writes the rest to temporary files.
const maxImportBody = maxImportFile + 1<<20

const importTooLarge = "Upload a file up to 10 MB"

// What an upload gets when all of it arrived and it is not a multipart form
// (the closing boundary is missing, for example): its size is not the reason.
const importNotAForm = "Couldn't read the upload: it is not a complete multipart form"

// importAPI takes an uploaded file (multipart "file") or {"url": "..."}.
func (s *Server) importAPI(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var data []byte
	var err error
	if strings.HasPrefix(r.Header.Get("Content-Type"), "multipart/") {
		r.Body = http.MaxBytesReader(w, r.Body, maxImportBody)
		body := trackBody(r)
		if err := r.ParseMultipartForm(maxImportFile); err != nil {
			// A form that arrived and can't be parsed is not a form; one that
			// did not arrive (too slow, cut short, too large) says so.
			status, msg := http.StatusBadRequest, importNotAForm
			if body.err != nil {
				status, msg = bodyReadFailure(r, body.err, importTooLarge)
			}
			httpError(w, status, msg)
			return
		}
		// Parts that went to temporary files are removed when the import ends.
		defer r.MultipartForm.RemoveAll()
		f, fh, ferr := r.FormFile("file")
		if ferr != nil {
			httpError(w, http.StatusBadRequest, "Choose a file to import")
			return
		}
		defer f.Close()
		// A file over the limit is refused, never cut short and parsed.
		if fh.Size > maxImportFile {
			httpError(w, http.StatusRequestEntityTooLarge, importTooLarge)
			return
		}
		data, err = io.ReadAll(f)
	} else {
		var in struct{ URL string }
		if !readJSON(w, r, &in) {
			return
		}
		data, err = s.runner.Fetch(r.Context(), strings.TrimSpace(in.URL), maxImportFile)
	}
	if err != nil {
		var fe *runner.FetchError
		if errors.As(err, &fe) {
			// The cause can name the target's addresses: log it, never answer it.
			slog.Warn("import fetch failed", "err", fe.Err)
		}
		httpError(w, http.StatusBadRequest, "Couldn't read the spec: "+err.Error())
		return
	}
	doc, err := spec.Parse(data)
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	name := "Imported API"
	version := "v1.0.0"
	desc := ""
	if doc.Info != nil {
		if doc.Info.Title != "" {
			name = doc.Info.Title
		}
		if doc.Info.Version != "" {
			version = normalizeVersion(doc.Info.Version)
		}
		desc = doc.Info.Description
	}
	id, err := s.saveNewAPI(r.Context(), p, name, desc, version, doc)
	if err != nil {
		saveAPIFailed(w, err)
		return
	}
	s.auditWrite(r, p, "api.imported", "api", id, name)
	writeJSON(w, http.StatusCreated, map[string]any{"id": id, "name": name, "operations": len(spec.Operations(doc))})
}

// ----- design -----

func (s *Server) listOperations(w http.ResponseWriter, r *http.Request) {
	_, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, spec.Operations(doc))
}

func (s *Server) getOperation(w http.ResponseWriter, r *http.Request) {
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	pub, _, err := s.published(r.Context(), a.ID)
	if err != nil {
		serverError(w, err)
		return
	}
	out, err := core.OperationDetail(doc, pub, r.URL.Query().Get("key"))
	if err != nil {
		httpError(w, http.StatusNotFound, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, out)
}

func (s *Server) updateOperation(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	var in core.OperationEdit
	if !readJSON(w, r, &in) {
		return
	}
	newKey, err := core.UpdateOperation(r.Context(), doc, in)
	if err != nil {
		var ee *core.EditError
		if errors.As(err, &ee) {
			httpError(w, ee.Status, ee.Msg)
			return
		}
		serverError(w, err)
		return
	}
	newMethod, _, _ := spec.SplitKey(newKey)
	raw, _ := spec.ToJSON(doc)
	if _, err := s.db.Exec(r.Context(), `UPDATE apis SET draft_spec=$2, updated_at=now() WHERE id=$1`, a.ID, raw); err != nil {
		serverError(w, err)
		return
	}
	if newKey != in.Key {
		_, _ = s.db.Exec(r.Context(), `UPDATE requests SET operation_key=$3, method=$4 WHERE api_id=$1 AND operation_key=$2`, a.ID, in.Key, newKey, newMethod)
	}
	s.audit(r.Context(), r, p, auditEntry{Action: "api.operation_updated", TargetType: "api", TargetID: a.ID, TargetLabel: a.Name,
		WorkspaceID: a.WorkspaceID, Details: map[string]any{"operation": newKey}})
	writeJSON(w, http.StatusOK, map[string]string{"key": newKey})
}

func (s *Server) lintAPI(w http.ResponseWriter, r *http.Request) {
	a, _, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, spec.Lint(a.DraftSpec))
}

func (s *Server) changesFor(ctx context.Context, a *apiRow, draft *openapi3.T) ([]spec.Change, string, string, error) {
	pub, pubVersion, err := s.published(ctx, a.ID)
	if err != nil {
		return nil, "", "", err
	}
	return core.Changes(draft, pub, pubVersion, a.DraftVersion)
}

func (s *Server) apiChanges(w http.ResponseWriter, r *http.Request) {
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	changes, from, next, err := s.changesFor(r.Context(), a, doc)
	if err != nil {
		serverError(w, err)
		return
	}
	breaking := false
	for _, c := range changes {
		breaking = breaking || c.Breaking
	}
	writeJSON(w, http.StatusOK, map[string]any{"from": from, "suggestedVersion": next, "changes": changes, "breaking": breaking})
}

func (s *Server) publishAPI(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !s.canPublish(p) {
		httpError(w, http.StatusForbidden, "Publishing needs a publisher role or group from your identity provider (ask your admin), or workspace owner access")
		return
	}
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	var in struct {
		Version string `json:"version"`
		Notify  bool   `json:"notify"`
	}
	if !readJSON(w, r, &in) {
		return
	}
	changes, _, suggested, err := s.changesFor(r.Context(), a, doc)
	if err != nil {
		serverError(w, err)
		return
	}
	version := normalizeVersion(in.Version)
	if strings.TrimSpace(in.Version) == "" {
		version = suggested
	}
	doc.Info.Version = strings.TrimPrefix(version, "v")
	raw, _ := spec.ToJSON(doc)
	changesJSON, _ := json.Marshal(changes)
	ctx := r.Context()
	tx, err := s.db.Begin(ctx)
	if err != nil {
		serverError(w, err)
		return
	}
	defer tx.Rollback(ctx)
	if _, err := tx.Exec(ctx, `INSERT INTO api_versions (api_id, version, spec, changes, published_by) VALUES ($1,$2,$3,$4,$5)`,
		a.ID, version, raw, changesJSON, p.UserID); err != nil {
		httpError(w, http.StatusConflict, version+" is already published. Pick a new version.")
		return
	}
	if _, err := tx.Exec(ctx, `
		UPDATE apis SET draft_spec=$2, current_version=$3, draft_version=$3,
		       status = CASE WHEN status='deprecated' THEN status ELSE 'published' END, updated_at=now()
		WHERE id=$1`, a.ID, raw, version); err != nil {
		serverError(w, err)
		return
	}
	if err := SyncRequests(ctx, tx, a.WorkspaceID, a.ID, doc, "{{base_url}}"); err != nil {
		serverError(w, err)
		return
	}
	if in.Notify {
		var lines []string
		for _, c := range changes {
			lines = append(lines, c.Text)
		}
		if len(lines) == 0 {
			lines = []string{"No API changes"}
		}
		if _, err := s.jobs.InsertTx(ctx, tx, jobs.PublishedArgs{
			WorkspaceID: a.WorkspaceID, APIName: a.Name, Version: version, Changes: lines,
			DocsURL: s.cfg.FrontendURL + "/docs/" + a.ID,
		}, nil); err != nil {
			serverError(w, err)
			return
		}
	}
	if err := tx.Commit(ctx); err != nil {
		serverError(w, err)
		return
	}
	s.audit(ctx, r, p, auditEntry{Action: "api.published", TargetType: "api", TargetID: a.ID, TargetLabel: a.Name + " " + version, WorkspaceID: a.WorkspaceID})
	writeJSON(w, http.StatusOK, map[string]any{"version": version, "changes": changes})
}

func (s *Server) discardAPI(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	a, _, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	tag, err := s.db.Exec(r.Context(), `
		UPDATE apis SET draft_spec = v.spec, draft_version = v.version, updated_at = now()
		FROM (SELECT spec, version FROM api_versions WHERE api_id=$1 ORDER BY published_at DESC LIMIT 1) v
		WHERE apis.id = $1`, a.ID)
	if err != nil {
		serverError(w, err)
		return
	}
	if tag.RowsAffected() == 0 {
		httpError(w, http.StatusBadRequest, "Nothing published yet, so there's nothing to go back to")
		return
	}
	s.auditWrite(r, p, "api.discarded", "api", a.ID, a.Name)
	w.WriteHeader(http.StatusNoContent)
}

// ----- docs -----

func (s *Server) apiDocs(w http.ResponseWriter, r *http.Request) {
	a, draft, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	doc, version, err := s.published(r.Context(), a.ID)
	if err != nil {
		serverError(w, err)
		return
	}
	isDraft := doc == nil
	if isDraft || r.URL.Query().Get("source") == "draft" {
		doc, version, isDraft = draft, a.DraftVersion, true
	}
	base := spec.BaseURL(doc)
	ops := core.DocOperations(doc)
	var mockURL string
	var slug string
	if err := s.db.QueryRow(r.Context(), `SELECT slug FROM mock_servers WHERE api_id=$1 AND enabled ORDER BY created_at LIMIT 1`, a.ID).Scan(&slug); err == nil {
		mockURL = s.cfg.PublicURL + "/mock/" + slug
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"id": a.ID, "name": a.Name, "version": version, "draft": isDraft, "baseUrl": base,
		"description": doc.Info.Description, "mockUrl": mockURL, "operations": ops,
	})
}

func (s *Server) downloadSpec(w http.ResponseWriter, r *http.Request) {
	a, doc, ok := s.apiOr404(w, r)
	if !ok {
		return
	}
	if r.URL.Query().Get("source") != "draft" {
		if pub, _, err := s.published(r.Context(), a.ID); err == nil && pub != nil {
			doc = pub
		}
	}
	raw, _ := spec.ToJSON(doc)
	if r.URL.Query().Get("format") == "json" {
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Content-Disposition", `attachment; filename="`+a.Slug+`.json"`)
		w.Write(raw)
		return
	}
	var v any
	_ = json.Unmarshal(raw, &v)
	out, _ := yaml.Marshal(v)
	w.Header().Set("Content-Type", "application/yaml")
	w.Header().Set("Content-Disposition", `attachment; filename="`+a.Slug+`.yaml"`)
	w.Write(out)
}
