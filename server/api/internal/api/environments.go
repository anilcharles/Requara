package api

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"sort"
	"strings"
	"time"

	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// ----- environments -----

func (s *Server) listEnvironments(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	rows, err := s.db.Query(r.Context(), `
		SELECT e.id, e.name, e.color, e.is_global, count(v.id)::int
		FROM environments e LEFT JOIN env_vars v ON v.env_id = e.id
		WHERE e.workspace_id=$1 GROUP BY e.id ORDER BY e.is_global, e.sort, e.name`, p.WorkspaceID)
	if err != nil {
		serverError(w, err)
		return
	}
	type env struct {
		ID       string `json:"id"`
		Name     string `json:"name"`
		Color    string `json:"color"`
		IsGlobal bool   `json:"isGlobal"`
		Count    int    `json:"count"`
	}
	out, err := pgx.CollectRows(rows, pgx.RowToStructByPos[env])
	if err != nil {
		serverError(w, err)
		return
	}
	active, _ := p.Prefs["activeEnvironmentId"].(string)
	found := false
	for _, e := range out {
		found = found || (e.ID == active && !e.IsGlobal)
	}
	if !found {
		active = ""
		for _, e := range out {
			if !e.IsGlobal {
				active = e.ID
				break
			}
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": out, "activeId": active})
}

func (s *Server) createEnvironment(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var in struct{ Name, Color string }
	if !readJSON(w, r, &in) {
		return
	}
	in.Name = strings.TrimSpace(in.Name)
	if in.Name == "" {
		httpError(w, http.StatusBadRequest, "Give the environment a name")
		return
	}
	if in.Color == "" {
		in.Color = "#1677FF"
	}
	var id string
	if err := s.db.QueryRow(r.Context(), `
		INSERT INTO environments (workspace_id, name, color, sort) VALUES ($1,$2,$3, 100) RETURNING id`,
		p.WorkspaceID, in.Name, in.Color).Scan(&id); err != nil {
		httpError(w, http.StatusConflict, "An environment with that name already exists")
		return
	}
	s.auditWrite(r, p, "environment.created", "environment", id, in.Name)
	writeJSON(w, http.StatusCreated, map[string]string{"id": id})
}

type varOut struct {
	ID       string `json:"id"`
	Key      string `json:"key"`
	Value    string `json:"value"` // always "" for secrets: they're write-only
	Kind     string `json:"kind"`
	Enabled  bool   `json:"enabled"`
	HasValue bool   `json:"hasValue"`
}

func (s *Server) envInWorkspace(ctx context.Context, ws, id string) bool {
	var ok bool
	_ = s.db.QueryRow(ctx, `SELECT true FROM environments WHERE workspace_id=$1 AND id::text=$2`, ws, id).Scan(&ok)
	return ok
}

func (s *Server) listVariables(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	id := chi.URLParam(r, "id")
	if !s.envInWorkspace(r.Context(), p.WorkspaceID, id) {
		httpError(w, http.StatusNotFound, "Environment not found")
		return
	}
	rows, err := s.db.Query(r.Context(), `
		SELECT id, key, CASE WHEN kind='secret' THEN '' ELSE value END, kind, enabled,
		       CASE WHEN kind='secret' THEN ciphertext <> '' ELSE value <> '' END
		FROM env_vars WHERE env_id::text=$1 ORDER BY sort, key`, id)
	if err != nil {
		serverError(w, err)
		return
	}
	out, err := pgx.CollectRows(rows, pgx.RowToStructByPos[varOut])
	if err != nil {
		serverError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// saveVariables replaces an environment's variables. Secret values are
// write-only: send "keep": true to leave a stored secret as it is.
func (s *Server) saveVariables(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	id := chi.URLParam(r, "id")
	ctx := r.Context()
	if !s.envInWorkspace(ctx, p.WorkspaceID, id) {
		httpError(w, http.StatusNotFound, "Environment not found")
		return
	}
	var in []struct {
		Key     string `json:"key"`
		Value   string `json:"value"`
		Kind    string `json:"kind"`
		Enabled bool   `json:"enabled"`
		Keep    bool   `json:"keep"`
	}
	if !readJSON(w, r, &in) {
		return
	}
	existing := map[string]string{} // secret key -> ciphertext
	if rows, err := s.db.Query(ctx, `SELECT key, ciphertext FROM env_vars WHERE env_id::text=$1 AND kind='secret'`, id); err == nil {
		for rows.Next() {
			var k, c string
			_ = rows.Scan(&k, &c)
			existing[k] = c
		}
		rows.Close()
	}
	tx, err := s.db.Begin(ctx)
	if err != nil {
		serverError(w, err)
		return
	}
	defer tx.Rollback(ctx)
	rows, err := tx.Query(ctx, `SELECT key FROM env_vars WHERE env_id::text=$1 ORDER BY sort`, id)
	if err != nil {
		serverError(w, err)
		return
	}
	before, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		serverError(w, err)
		return
	}
	if _, err := tx.Exec(ctx, `DELETE FROM env_vars WHERE env_id::text=$1`, id); err != nil {
		serverError(w, err)
		return
	}
	seen := map[string]bool{}
	for i, v := range in {
		v.Key = strings.TrimSpace(v.Key)
		if v.Key == "" {
			continue
		}
		if seen[v.Key] {
			httpError(w, http.StatusBadRequest, "Variable "+v.Key+" appears twice")
			return
		}
		seen[v.Key] = true
		if v.Kind != "secret" && v.Kind != "script" {
			v.Kind = "default"
		}
		value, ct := v.Value, ""
		if v.Kind == "secret" {
			value = ""
			if v.Keep {
				ct = existing[v.Key]
			} else if v.Value != "" {
				if ct, err = s.bao.Encrypt(ctx, transitKey(p.WorkspaceID), v.Value); err != nil {
					serverError(w, err)
					return
				}
			}
		}
		if _, err := tx.Exec(ctx, `INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort) VALUES ($1,$2,$3,$4,$5,$6,$7)`,
			id, v.Key, value, ct, v.Kind, v.Enabled, i); err != nil {
			serverError(w, err)
			return
		}
	}
	if err := tx.Commit(ctx); err != nil {
		serverError(w, err)
		return
	}
	// Names only: values (secrets above all) never go into the audit log.
	var removed []string
	for _, k := range before {
		if !seen[k] {
			removed = append(removed, k)
		}
	}
	s.auditVariables(r, p, id, sortedKeys(seen), removed, nil)
	s.listVariables(w, r)
}

// ----- history -----

func (s *Server) listHistory(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	q := r.URL.Query()
	rows, err := s.db.Query(r.Context(), `
		SELECT id, request_id, method, url, status, duration_ms, size_bytes, env_name, error, created_at
		FROM history WHERE workspace_id=$1
		  AND ($2 = '' OR url ILIKE '%' || $2 || '%' OR status::text = $2)
		  AND ($3 = '' OR method = $3)
		  AND ($4 = '' OR (status / 100)::text || 'xx' = $4 OR ($4 = 'error' AND status = 0))
		  AND ($5 = '' OR env_name = $5)
		ORDER BY created_at DESC LIMIT 200`,
		p.WorkspaceID, strings.TrimSpace(q.Get("q")), strings.ToUpper(q.Get("method")), q.Get("status"), q.Get("env"))
	if err != nil {
		serverError(w, err)
		return
	}
	type item struct {
		ID         string    `json:"id"`
		RequestID  *string   `json:"requestId"`
		Method     string    `json:"method"`
		URL        string    `json:"url"`
		Status     int       `json:"status"`
		DurationMs int       `json:"durationMs"`
		SizeBytes  int       `json:"sizeBytes"`
		EnvName    string    `json:"envName"`
		Error      string    `json:"error"`
		CreatedAt  time.Time `json:"createdAt"`
	}
	out, err := pgx.CollectRows(rows, pgx.RowToStructByPos[item])
	if err != nil {
		serverError(w, err)
		return
	}
	s.writeJSONFor(w, r, p, http.StatusOK, out)
}

func (s *Server) getHistory(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	var res runner.Result
	var reqH, resH, tl, tests []byte
	var object string
	var requestID *string
	err := s.db.QueryRow(r.Context(), `
		SELECT request_id, method, url, status, duration_ms, size_bytes, error, req_headers, res_headers, res_body, body_object, timeline, tests
		FROM history WHERE workspace_id=$1 AND id::text=$2`, p.WorkspaceID, chi.URLParam(r, "id")).
		Scan(&requestID, &res.Method, &res.URL, &res.Status, &res.DurationMs, &res.SizeBytes, &res.Error, &reqH, &resH, &res.Body, &object, &tl, &tests)
	if notFound(err) {
		httpError(w, http.StatusNotFound, "Not found")
		return
	}
	if err != nil {
		serverError(w, err)
		return
	}
	_ = json.Unmarshal(reqH, &res.ReqHeaders)
	_ = json.Unmarshal(resH, &res.ResHeaders)
	_ = json.Unmarshal(tl, &res.Timeline)
	_ = json.Unmarshal(tests, &res.Tests)
	res.StatusText = http.StatusText(res.Status)
	if object != "" {
		if b, err := s.s3.Get(r.Context(), object); err == nil {
			res.Body = string(b)
		}
	}
	s.writeJSONFor(w, r, p, http.StatusOK, map[string]any{"requestId": requestID, "result": res})
}

func (s *Server) clearHistory(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	rows, err := s.db.Query(r.Context(), `DELETE FROM history WHERE workspace_id=$1 AND user_id=$2 RETURNING body_object`, p.WorkspaceID, p.UserID)
	if err != nil {
		serverError(w, err)
		return
	}
	objects, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		serverError(w, err)
		return
	}
	for _, o := range objects {
		if o != "" {
			_ = s.s3.Delete(r.Context(), o)
		}
	}
	s.audit(r.Context(), r, p, auditEntry{Action: "history.cleared", WorkspaceID: p.WorkspaceID,
		Details: map[string]any{"client": callerClient(r, p), "entries": len(objects)}})
	w.WriteHeader(http.StatusNoContent)
}

// callerClient names how the caller authenticated, for audit rows: mcp
// (requara-cli mcp), desktop (an sd_ session token), web (the session
// cookie) or api (an API key used directly).
func callerClient(r *http.Request, p *Principal) string {
	bearer, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	switch {
	case p.Client != "":
		return p.Client
	case strings.HasPrefix(bearer, desktopTokenPrefix):
		return "desktop"
	case p.SessionHash != nil:
		return "web"
	default:
		return "api"
	}
}

// updateEnvironment renames an environment or changes its colour.
func (s *Server) updateEnvironment(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	var in struct {
		Name  *string `json:"name"`
		Color *string `json:"color"`
	}
	if !readJSON(w, r, &in) {
		return
	}
	if in.Name != nil && strings.TrimSpace(*in.Name) == "" {
		httpError(w, http.StatusBadRequest, "Give the environment a name")
		return
	}
	var name, color *string
	if in.Name != nil {
		n := strings.TrimSpace(*in.Name)
		name = &n
	}
	color = in.Color
	tag, err := s.db.Exec(r.Context(), `
		UPDATE environments SET name=COALESCE($3, name), color=COALESCE($4, color)
		WHERE workspace_id=$1 AND id::text=$2 AND NOT is_global`, p.WorkspaceID, chi.URLParam(r, "id"), name, color)
	if isUniqueViolation(err) {
		httpError(w, http.StatusConflict, "An environment with that name already exists")
		return
	}
	if err != nil {
		serverError(w, err)
		return
	}
	if tag.RowsAffected() == 0 {
		httpError(w, http.StatusNotFound, "Environment not found")
		return
	}
	label := ""
	if name != nil {
		label = *name
	}
	s.auditWrite(r, p, "environment.updated", "environment", chi.URLParam(r, "id"), label)
	w.WriteHeader(http.StatusNoContent)
}

// auditVariables records which variables of an environment changed, by
// name only: values, secret or not, never reach the audit log.
func (s *Server) auditVariables(r *http.Request, p *Principal, envID string, changed, removed []string, renamed map[string]string) {
	d := map[string]any{}
	if len(changed) > 0 {
		d["changed"] = changed
	}
	if len(removed) > 0 {
		d["removed"] = removed
	}
	if len(renamed) > 0 {
		d["renamed"] = renamed
	}
	s.audit(r.Context(), r, p, auditEntry{
		Action: "environment.variables_changed", TargetType: "environment", TargetID: envID, WorkspaceID: p.WorkspaceID, Details: d,
	})
}

// isUniqueViolation reports whether err is a Postgres unique_violation.
func isUniqueViolation(err error) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "23505"
}

// isForeignKeyViolation reports whether err is a Postgres foreign_key_violation.
func isForeignKeyViolation(err error) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "23503"
}

// patchVariables changes single variables in one transaction, so variables
// it doesn't name (and edits made meanwhile) stay as they are. Every field of
// the body is optional:
//
//	{"set": {k: v}, "secrets": {k: v}, "script": {k: v}, "order": [k],
//	 "remove": [k], "rename": {old: new}, "enabled": {k: bool}}
//
// set, secrets and script write a value of kind default, secret and script;
// a key may appear in only one of them. A new variable is enabled and goes
// last; an existing one keeps its enabled flag and its place. JSON objects
// carry no order, so order lists the keys of set, secrets and script in the
// order new ones are appended: {"set": {"x": "1", "base": "2"}, "order":
// ["x", "base"]} adds x, then base. Keys order doesn't list come after the
// listed ones, sorted by group (set, secrets, script) and then by key; names
// in order that the patch doesn't set are ignored. A secrets
// entry with an empty value keeps an existing secret's ciphertext; for any
// other key it is a 400 (a secret with nothing in it).
//
// rename changes a key in place and keeps its value or ciphertext, kind,
// enabled flag and place. The renames apply together, so their order
// doesn't matter: swaps ({a: b, b: a}) and chains ({a: b, b: c}) work. An
// old key that doesn't exist is skipped (someone may have removed it
// meanwhile). A new key is a 409, and nothing in the patch is applied, when
// it names a variable that stays (one not removed or renamed away) or when
// two renames share it. enabled turns the named variables on or off; keys
// that don't exist are skipped.
//
// The steps run in this order: remove, rename, set/secrets/script, enabled,
// so one patch can rename a key and then set it under its new name. The
// answer is the full list, as GET returns it.

func (s *Server) patchVariables(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	id := chi.URLParam(r, "id")
	ctx := r.Context()
	if !s.envInWorkspace(ctx, p.WorkspaceID, id) {
		httpError(w, http.StatusNotFound, "Environment not found")
		return
	}
	var in struct {
		Set     map[string]string `json:"set"`
		Secrets map[string]string `json:"secrets"`
		Script  map[string]string `json:"script"`
		Remove  []string          `json:"remove"`
		Rename  map[string]string `json:"rename"`
		Enabled map[string]bool   `json:"enabled"`
		Order   []string          `json:"order"`
	}
	if !readJSON(w, r, &in) {
		return
	}
	// keep marks an empty secrets entry: keep the stored ciphertext.
	type change struct {
		key, value, ct, kind string
		keep                 bool
	}
	var changes []change
	seen := map[string]bool{}
	for _, group := range []struct {
		m    map[string]string
		kind string
	}{{in.Set, "default"}, {in.Secrets, "secret"}, {in.Script, "script"}} {
		for _, k := range sortedKeys(group.m) {
			key := strings.TrimSpace(k)
			if key == "" {
				httpError(w, http.StatusBadRequest, "A variable needs a key")
				return
			}
			if seen[key] {
				httpError(w, http.StatusBadRequest, "Variable "+key+" appears twice")
				return
			}
			seen[key] = true
			c := change{key: key, value: group.m[k], kind: group.kind}
			if c.kind == "secret" {
				if c.value == "" {
					c.keep = true
				} else {
					ct, err := s.bao.Encrypt(ctx, transitKey(p.WorkspaceID), c.value)
					if err != nil {
						serverError(w, err)
						return
					}
					c.ct = ct
				}
				c.value = ""
			}
			changes = append(changes, c)
		}
	}
	// New rows go last in the order "order" lists them; the rest follow.
	rank := map[string]int{}
	for _, k := range in.Order {
		if k = strings.TrimSpace(k); k != "" {
			if _, dup := rank[k]; !dup {
				rank[k] = len(rank)
			}
		}
	}
	rankOf := func(key string) int {
		if r, ok := rank[key]; ok {
			return r
		}
		return len(rank)
	}
	sort.SliceStable(changes, func(i, j int) bool { return rankOf(changes[i].key) < rankOf(changes[j].key) })
	var renames []varRename
	renamedFrom := map[string]bool{}
	renamedTo := map[string]string{} // new key -> old key
	for _, k := range sortedKeys(in.Rename) {
		from, to := strings.TrimSpace(k), strings.TrimSpace(in.Rename[k])
		if from == "" || to == "" {
			httpError(w, http.StatusBadRequest, "A variable needs a key")
			return
		}
		if from == to {
			continue
		}
		if renamedFrom[from] {
			httpError(w, http.StatusBadRequest, "Variable "+from+" appears twice")
			return
		}
		if other, ok := renamedTo[to]; ok {
			httpError(w, http.StatusConflict, "Variables "+other+" and "+from+" can't both be renamed to "+to)
			return
		}
		renamedFrom[from] = true
		renamedTo[to] = from
		renames = append(renames, varRename{from, to})
	}
	tx, err := s.db.Begin(ctx)
	if err != nil {
		serverError(w, err)
		return
	}
	defer tx.Rollback(ctx)
	// Lock the environment so a full PUT or another patch waits its turn.
	if _, err := tx.Exec(ctx, `SELECT 1 FROM environments WHERE id::text=$1 FOR UPDATE`, id); err != nil {
		serverError(w, err)
		return
	}
	if len(in.Remove) > 0 {
		if _, err := tx.Exec(ctx, `DELETE FROM env_vars WHERE env_id::text=$1 AND key = ANY($2)`, id, in.Remove); err != nil {
			serverError(w, err)
			return
		}
	}
	if len(renames) > 0 {
		if status, msg, err := renameVariables(ctx, tx, id, renames); err != nil {
			serverError(w, err)
			return
		} else if status != 0 {
			httpError(w, status, msg)
			return
		}
	}
	for _, c := range changes {
		if c.keep {
			var kind string
			err := tx.QueryRow(ctx, `SELECT kind FROM env_vars WHERE env_id::text=$1 AND key=$2`, id, c.key).Scan(&kind)
			if err != nil && !notFound(err) {
				serverError(w, err)
				return
			}
			if kind != "secret" {
				httpError(w, http.StatusBadRequest, "Give the secret "+c.key+" a value")
				return
			}
			continue // an existing secret: its ciphertext stays
		}
		if _, err := tx.Exec(ctx, `
			INSERT INTO env_vars (env_id, key, value, ciphertext, kind, enabled, sort)
			VALUES ($1::uuid, $2, $3, $4, $5, true,
			        (SELECT COALESCE(max(sort)+1, 0) FROM env_vars WHERE env_id=$1::uuid))
			ON CONFLICT (env_id, key) DO UPDATE
			SET value=EXCLUDED.value, ciphertext=EXCLUDED.ciphertext, kind=EXCLUDED.kind, updated_at=now()`,
			id, c.key, c.value, c.ct, c.kind); err != nil {
			serverError(w, err)
			return
		}
	}
	for _, k := range sortedKeys(in.Enabled) {
		if _, err := tx.Exec(ctx, `UPDATE env_vars SET enabled=$3, updated_at=now() WHERE env_id::text=$1 AND key=$2`,
			id, strings.TrimSpace(k), in.Enabled[k]); err != nil {
			serverError(w, err)
			return
		}
	}
	if err := tx.Commit(ctx); err != nil {
		serverError(w, err)
		return
	}
	changed := map[string]bool{}
	for _, c := range changes {
		changed[c.key] = true
	}
	for _, k := range sortedKeys(in.Enabled) {
		changed[strings.TrimSpace(k)] = true
	}
	var removed []string
	for _, k := range in.Remove {
		removed = append(removed, k)
	}
	renamed := map[string]string{}
	for _, rn := range renames {
		renamed[rn.from] = rn.to
	}
	s.auditVariables(r, p, id, sortedKeys(changed), removed, renamed)
	s.listVariables(w, r)
}

// varRename is one entry of a variables patch's rename map.
type varRename struct{ from, to string }

// renameVariables applies renames together inside tx, after the patch's
// removes. It checks every new key first: a 409 (status and message) when a
// new key names a variable that stays, i.e. one not renamed away. Then it
// moves each renamed row to a temporary key made from its id and from there
// to its new key, so swaps and chains don't trip the unique key one row at
// a time. Old keys that don't exist are skipped.
func renameVariables(ctx context.Context, tx pgx.Tx, envID string, renames []varRename) (int, string, error) {
	rows, err := tx.Query(ctx, `SELECT id::text, key FROM env_vars WHERE env_id::text=$1`, envID)
	if err != nil {
		return 0, "", err
	}
	rowID := map[string]string{} // key -> row id
	for rows.Next() {
		var rid, key string
		if err := rows.Scan(&rid, &key); err != nil {
			rows.Close()
			return 0, "", err
		}
		rowID[key] = rid
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return 0, "", err
	}
	var apply []varRename
	away := map[string]bool{}
	for _, rn := range renames {
		if _, ok := rowID[rn.from]; ok {
			apply = append(apply, rn)
			away[rn.from] = true
		}
	}
	for _, rn := range apply {
		if _, taken := rowID[rn.to]; taken && !away[rn.to] {
			return http.StatusConflict, "A variable named " + rn.to + " already exists", nil
		}
	}
	if len(apply) == 0 {
		return 0, "", nil
	}
	ids := make([]string, len(apply))
	for i, rn := range apply {
		ids[i] = rowID[rn.from]
	}
	if _, err := tx.Exec(ctx, `UPDATE env_vars SET key='requara-rename:'||id::text WHERE id::text = ANY($1)`, ids); err != nil {
		return 0, "", err
	}
	for i, rn := range apply {
		_, err := tx.Exec(ctx, `UPDATE env_vars SET key=$2, updated_at=now() WHERE id::text=$1`, ids[i], rn.to)
		if isUniqueViolation(err) {
			return http.StatusConflict, "A variable named " + rn.to + " already exists", nil
		}
		if err != nil {
			return 0, "", err
		}
	}
	return 0, "", nil
}

// sortedKeys is m's keys in order, so a patch applies the same way each time.
func sortedKeys[V any](m map[string]V) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

// deleteEnvironment deletes an environment and its variables. Globals stay.
func (s *Server) deleteEnvironment(w http.ResponseWriter, r *http.Request) {
	p := principal(r)
	if !requireEdit(w, p) {
		return
	}
	id := chi.URLParam(r, "id")
	tag, err := s.db.Exec(r.Context(), `DELETE FROM environments WHERE workspace_id=$1 AND id::text=$2 AND NOT is_global`,
		p.WorkspaceID, id)
	if err != nil {
		serverError(w, err)
		return
	}
	if tag.RowsAffected() == 0 {
		httpError(w, http.StatusNotFound, "Environment not found")
		return
	}
	s.auditWrite(r, p, "environment.deleted", "environment", id, "")
	// Forget preferences that point at the deleted environment.
	for _, pref := range []string{"activeEnvironmentId", "defaultEnvironmentId"} {
		if _, err := s.db.Exec(r.Context(), `UPDATE users SET prefs = prefs - $1::text WHERE prefs->>$1 = $2`, pref, id); err != nil {
			serverError(w, err)
			return
		}
	}
	w.WriteHeader(http.StatusNoContent)
}
