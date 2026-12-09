package api

import (
	"context"
	"encoding/csv"
	"encoding/json"
	"log/slog"
	"net"
	"net/http"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
)

// auditEntry is one event in the audit log. The actor comes from the
// principal unless ActorKind is set (sign-ins, SCIM, the system).
type auditEntry struct {
	Action      string // area.verb: auth.signin, user.disabled, workspace.created, …
	Outcome     string // success (default) | failure
	ActorKind   string
	ActorID     string
	ActorLabel  string
	TargetType  string
	TargetID    string
	TargetLabel string
	WorkspaceID string
	Details     map[string]any
	// sideRecord marks a row written along the way (a script's variable
	// changes during a send or run) that doesn't stand for the call itself:
	// it doesn't stop auditMCP writing the call's own row.
	sideRecord bool
}

// auditedKey marks, in an MCP call's context, that the handler wrote the
// call's own audit row (see auditMCP).
type auditedKey struct{}

// audit records an event. It never fails the request: a write error is logged.
func (s *Server) audit(ctx context.Context, r *http.Request, p *Principal, e auditEntry) {
	if !e.sideRecord {
		if done, ok := ctx.Value(auditedKey{}).(*atomic.Bool); ok {
			done.Store(true)
		} else if r != nil {
			if done, ok := r.Context().Value(auditedKey{}).(*atomic.Bool); ok {
				done.Store(true)
			}
		}
	}
	if e.Outcome == "" {
		e.Outcome = "success"
	}
	if e.ActorKind == "" && p != nil {
		switch p.Kind {
		case "token":
			e.ActorKind, e.ActorID, e.ActorLabel = "token", p.TokenID, p.TokenName
		default:
			e.ActorKind, e.ActorID, e.ActorLabel = "user", p.UserID, p.Email
		}
	}
	if e.ActorKind == "" {
		e.ActorKind = "system"
	}
	if e.Details == nil {
		e.Details = map[string]any{}
	}
	if p != nil && p.KeyID != "" {
		if _, ok := e.Details["apiKeyId"]; !ok {
			e.Details["apiKeyId"] = p.KeyID
		}
	}
	if p != nil && p.Client != "" {
		if _, ok := e.Details["client"]; !ok {
			e.Details["client"] = p.Client
		}
	}
	// A monitor run acts as its creator; mark its rows so they don't read
	// as the creator's own action.
	if p != nil && p.MonitorID != "" {
		if _, ok := e.Details["source"]; !ok {
			e.Details["source"] = "monitor"
			e.Details["monitorId"] = p.MonitorID
		}
	}
	details, _ := json.Marshal(e.Details)
	var ws *string
	if e.WorkspaceID != "" {
		ws = &e.WorkspaceID
	}
	ip, ua := "", ""
	if r != nil {
		ip, ua = r.RemoteAddr, r.UserAgent()
		if host, _, err := net.SplitHostPort(ip); err == nil {
			ip = host
		}
	}
	if _, err := s.db.Exec(context.WithoutCancel(ctx), `
		INSERT INTO audit_events (actor_kind, actor_id, actor_label, action, outcome, target_type, target_id, target_label, workspace_id, ip, user_agent, details)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)`,
		e.ActorKind, e.ActorID, e.ActorLabel, e.Action, e.Outcome, e.TargetType, e.TargetID, e.TargetLabel, ws, ip, ua, details); err != nil {
		slog.Error("audit log write failed", "action", e.Action, "err", err)
	}
}

type auditEvent struct {
	ID          int64          `json:"id"`
	At          time.Time      `json:"at"`
	ActorKind   string         `json:"actorKind"`
	ActorID     string         `json:"actorId"`
	ActorLabel  string         `json:"actorLabel"`
	Action      string         `json:"action"`
	Outcome     string         `json:"outcome"`
	TargetType  string         `json:"targetType"`
	TargetID    string         `json:"targetId"`
	TargetLabel string         `json:"targetLabel"`
	WorkspaceID *string        `json:"workspaceId"`
	IP          string         `json:"ip"`
	UserAgent   string         `json:"userAgent"`
	Details     map[string]any `json:"details"`
}

// auditQuery turns ?action=&actor=&outcome=&q=&from=&to=&before= into SQL.
func auditQuery(r *http.Request) (string, []any) {
	q := r.URL.Query()
	where := []string{"true"}
	var args []any
	arg := func(v any) string {
		args = append(args, v)
		return "$" + strconv.Itoa(len(args))
	}
	if v := q.Get("action"); v != "" {
		if strings.HasSuffix(v, ".") {
			where = append(where, "action LIKE "+arg(v+"%")) // a whole area: "auth."
		} else {
			where = append(where, "action = "+arg(v))
		}
	}
	if v := q.Get("outcome"); v == "success" || v == "failure" {
		where = append(where, "outcome = "+arg(v))
	}
	if v := q.Get("actor"); v != "" {
		where = append(where, "(actor_id = "+arg(v)+" OR actor_label ILIKE "+arg("%"+v+"%")+")")
	}
	if v := q.Get("q"); v != "" {
		n := arg("%" + v + "%")
		where = append(where, "(actor_label ILIKE "+n+" OR target_label ILIKE "+n+" OR action ILIKE "+n+" OR details::text ILIKE "+n+")")
	}
	if t, err := time.Parse(time.RFC3339, q.Get("from")); err == nil {
		where = append(where, "at >= "+arg(t))
	}
	if t, err := time.Parse(time.RFC3339, q.Get("to")); err == nil {
		where = append(where, "at < "+arg(t))
	}
	if v, err := strconv.ParseInt(q.Get("before"), 10, 64); err == nil {
		where = append(where, "id < "+arg(v))
	}
	return strings.Join(where, " AND "), args
}

func (s *Server) listAudit(w http.ResponseWriter, r *http.Request) {
	where, args := auditQuery(r)
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	if limit <= 0 || limit > 500 {
		limit = 100
	}
	rows, err := s.db.Query(r.Context(), `
		SELECT id, at, actor_kind, actor_id, actor_label, action, outcome, target_type, target_id, target_label, workspace_id, ip, user_agent, details
		FROM audit_events WHERE `+where+` ORDER BY id DESC LIMIT `+strconv.Itoa(limit+1), args...)
	if err != nil {
		serverError(w, err)
		return
	}
	defer rows.Close()
	out := []auditEvent{}
	for rows.Next() {
		var e auditEvent
		if err := rows.Scan(&e.ID, &e.At, &e.ActorKind, &e.ActorID, &e.ActorLabel, &e.Action, &e.Outcome, &e.TargetType,
			&e.TargetID, &e.TargetLabel, &e.WorkspaceID, &e.IP, &e.UserAgent, &e.Details); err != nil {
			serverError(w, err)
			return
		}
		out = append(out, e)
	}
	more := len(out) > limit
	if more {
		out = out[:limit]
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": out, "more": more, "retentionDays": s.cfg.AuditRetentionDays})
}

// exportAudit streams the filtered log as CSV.
func (s *Server) exportAudit(w http.ResponseWriter, r *http.Request) {
	where, args := auditQuery(r)
	rows, err := s.db.Query(r.Context(), `
		SELECT id, at, actor_kind, actor_id, actor_label, action, outcome, target_type, target_id, target_label,
		       COALESCE(workspace_id::text, ''), ip, user_agent, details::text
		FROM audit_events WHERE `+where+` ORDER BY id DESC LIMIT 100000`, args...)
	if err != nil {
		serverError(w, err)
		return
	}
	defer rows.Close()
	w.Header().Set("Content-Type", "text/csv; charset=utf-8")
	w.Header().Set("Content-Disposition", `attachment; filename="requara-audit-`+time.Now().UTC().Format("20060102-150405")+`.csv"`)
	cw := csv.NewWriter(w)
	_ = cw.Write([]string{"id", "time", "actor_kind", "actor_id", "actor", "action", "outcome", "target_type", "target_id", "target", "workspace_id", "ip", "user_agent", "details"})
	for rows.Next() {
		var id int64
		var at time.Time
		f := make([]string, 12)
		if err := rows.Scan(&id, &at, &f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6], &f[7], &f[8], &f[9], &f[10], &f[11]); err != nil {
			slog.Error("audit export", "err", err)
			break
		}
		rec := append([]string{strconv.FormatInt(id, 10), at.UTC().Format(time.RFC3339)}, f...)
		for i, v := range rec {
			rec[i] = csvSafe(v)
		}
		_ = cw.Write(rec)
	}
	cw.Flush()
	s.audit(r.Context(), r, principal(r), auditEntry{Action: "audit.exported", Details: map[string]any{"filter": r.URL.RawQuery}})
}

// csvSafe stops spreadsheet apps from running a cell as a formula.
func csvSafe(v string) string {
	if v != "" && strings.ContainsRune("=+-@\t\r", rune(v[0])) {
		return "'" + v
	}
	return v
}

// Prune deletes audit events older than the retention period and expired
// sign-in state. main runs it daily.
func (s *Server) Prune(ctx context.Context) {
	if s.cfg.AuditRetentionDays > 0 {
		tag, err := s.db.Exec(ctx, `DELETE FROM audit_events WHERE at < now() - make_interval(days => $1)`, s.cfg.AuditRetentionDays)
		if err != nil {
			slog.Error("audit prune", "err", err)
		} else if tag.RowsAffected() > 0 {
			slog.Info("audit log pruned", "deleted", tag.RowsAffected(), "retention_days", s.cfg.AuditRetentionDays)
		}
	}
	_, _ = s.db.Exec(ctx, `DELETE FROM auth_states WHERE expires_at < now()`)
	_, _ = s.db.Exec(ctx, `DELETE FROM email_logins WHERE expires_at < now() - interval '1 day'`)
	_, _ = s.db.Exec(ctx, `DELETE FROM desktop_codes WHERE expires_at < now()`)
	_, _ = s.db.Exec(ctx, `DELETE FROM sessions WHERE expires_at < now()`)
}

// auditWrite records a change to workspace content (collections, requests,
// examples, cookies) made by the caller, whichever client sent it.
func (s *Server) auditWrite(r *http.Request, p *Principal, action, targetType, targetID, targetLabel string) {
	s.audit(r.Context(), r, p, auditEntry{
		Action: action, TargetType: targetType, TargetID: targetID, TargetLabel: targetLabel, WorkspaceID: p.WorkspaceID,
	})
}

// callerClient names how the caller authenticated, for audit rows: mcp
// (requara-cli mcp), desktop (an sd_ session token), web (the session
// cookie) or api (an API key used directly). p may be nil on routes outside
// authenticate (sign-out); then the session cookie stands for web.
func callerClient(r *http.Request, p *Principal) string {
	bearer, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	switch {
	case p != nil && p.Client != "":
		return p.Client
	case strings.HasPrefix(bearer, desktopTokenPrefix):
		return "desktop"
	case p != nil && p.SessionHash != nil:
		return "web"
	case p == nil && hasCookie(r, sessionCookie):
		return "web"
	default:
		return "api"
	}
}

func hasCookie(r *http.Request, name string) bool {
	_, err := r.Cookie(name)
	return err == nil
}
