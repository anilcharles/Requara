// Package api is Requara's HTTP layer: the JSON API used by the web app, the
// sign-in endpoints, and the public mock-server endpoints.
package api

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"slices"
	"strings"
	"sync/atomic"
	"time"

	"github.com/anilcharles/requara/server/api/internal/auth"
	"github.com/anilcharles/requara/server/api/internal/bao"
	"github.com/anilcharles/requara/server/api/internal/config"
	"github.com/anilcharles/requara/server/api/internal/events"
	"github.com/anilcharles/requara/server/api/internal/runner"
	"github.com/anilcharles/requara/server/api/internal/storage"
	"github.com/go-chi/chi/v5"
	"github.com/go-chi/chi/v5/middleware"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/riverqueue/river"
)

type Server struct {
	cfg    *config.Config
	db     *pgxpool.Pool
	bao    *bao.Client
	signin *auth.Manager
	runner *runner.Runner
	s3     *storage.S3
	jobs   *river.Client[pgx.Tx]
	hub    *events.Hub
}

func New(cfg *config.Config, db *pgxpool.Pool, b *bao.Client, signin *auth.Manager, s3 *storage.S3, jobs *river.Client[pgx.Tx]) *Server {
	return &Server{cfg: cfg, db: db, bao: b, s3: s3, jobs: jobs, hub: events.NewHub(), signin: signin,
		// Outbound calls honour HTTPS_PROXY, HTTP_PROXY and NO_PROXY.
		runner: &runner.Runner{AllowPrivateNetwork: cfg.AllowPrivateNetwork, Proxy: http.ProxyFromEnvironment}}
}

func (s *Server) Routes() http.Handler {
	r := chi.NewRouter()
	r.Use(middleware.RealIP, middleware.Recoverer, requestLog)

	r.Get("/healthz", func(w http.ResponseWriter, _ *http.Request) { w.Write([]byte("ok")) })

	r.Route("/auth", func(r chi.Router) {
		r.Post("/desktop/token", s.desktopToken)
		r.Get("/providers", s.providers)
		r.Get("/login", s.login)
		r.Get("/callback", s.callback)
		r.Post("/logout", s.logout)
		// SAML 2.0: metadata for the identity provider, and where it posts back.
		r.Get("/saml/{id}/metadata", s.samlMetadata)
		r.Post("/saml/{id}/acs", s.samlACS)
		// One-time email links.
		r.Get("/email", s.emailFlow)
		r.Post("/email/start", s.emailStart)
		r.Post("/email/verify", s.emailVerify)
	})

	// SCIM 2.0 provisioning, with an admin token.
	r.Route("/scim/v2", func(r chi.Router) {
		r.Use(s.adminOnly)
		r.Get("/ServiceProviderConfig", s.scimServiceProviderConfig)
		r.Get("/ResourceTypes", s.scimResourceTypes)
		r.Get("/Users", s.scimListUsers)
		r.Post("/Users", s.scimCreateUser)
		r.Get("/Users/{id}", s.scimGetUser)
		r.Put("/Users/{id}", s.scimReplaceUser)
		r.Patch("/Users/{id}", s.scimPatchUser)
		r.Delete("/Users/{id}", s.scimDeleteUser)
		r.HandleFunc("/Groups", s.scimGroups)
		r.HandleFunc("/Groups/*", s.scimGroups)
	})

	r.HandleFunc("/mock/{slug}/*", s.serveMock)

	r.Route("/api", func(r chi.Router) {
		r.Get("/version", s.version)
		// requara-cli files from this server's own GitHub release (no sign-in).
		r.Get("/downloads/{file}", s.cliDownload)
		r.Head("/downloads/{file}", s.cliDownload) // curl -I

		// Instance administration: admins from REQUARA_ADMIN_EMAILS, or an admin token.
		r.Route("/admin", func(r chi.Router) {
			r.Use(s.adminOnly)
			r.Get("/overview", s.adminOverview)
			r.Get("/users", s.adminUsers)
			r.Get("/users/{id}", s.adminUser)
			r.Post("/users/{id}/deactivate", s.adminDeactivateUser)
			r.Post("/users/{id}/reactivate", s.adminReactivateUser)
			r.Post("/users/{id}/signout", s.adminSignOutUser)
			r.Delete("/users/{id}", s.adminDeleteUser)
			r.Get("/invites", s.adminInvites)
			r.Post("/invites", s.adminInvite)
			r.Delete("/invites/{id}", s.adminRevokeInvite)
			r.Get("/workspaces", s.adminWorkspaces)
			r.Post("/workspaces", s.adminCreateWorkspace)
			r.Patch("/workspaces/{id}", s.adminUpdateWorkspace)
			r.Delete("/workspaces/{id}", s.adminDeleteWorkspace)
			r.Get("/workspaces/{id}/members", s.adminWorkspaceMembers)
			r.Put("/workspaces/{id}/members/{userId}", s.adminSetMember)
			r.Delete("/workspaces/{id}/members/{userId}", s.adminRemoveMember)
			r.Get("/directory", s.adminDirectory)
			r.Get("/audit", s.listAudit)
			r.Get("/audit.csv", s.exportAudit)
			r.Get("/settings", s.adminGetSettings)
			r.Put("/settings", s.adminPutSettings)
			r.Post("/history/purge", s.adminPurgeHistory)
			r.Group(func(r chi.Router) {
				r.Use(sessionAdminOnly)
				r.Get("/tokens", s.adminTokens)
				r.Post("/tokens", s.adminCreateToken)
				r.Delete("/tokens/{id}", s.adminRevokeToken)
			})
		})

		r.Group(func(r chi.Router) {
			r.Use(s.authenticate)

			r.Get("/me", s.me)
			r.Patch("/me/preferences", s.updatePrefs)
			r.Group(func(r chi.Router) {
				r.Use(sessionOnly) // keys and sessions can't be managed with an API key
				r.Get("/me/sessions", s.listSessions)
				r.Delete("/me/sessions/{id}", s.deleteSession)
				r.Delete("/me/sessions", s.deleteOtherSessions)
				r.Get("/me/keys", s.listKeys)
				r.Post("/me/keys", s.createKey)
				r.Delete("/me/keys/{id}", s.revokeKey)
			})

			r.Get("/instance", s.instance)
			r.Get("/workspaces", s.listWorkspaces)
			r.Post("/workspaces", s.newWorkspace)
			r.Get("/members", s.listMembers)
			r.Post("/members/invite", s.invite)
			r.Delete("/members/invite", s.revokeInvite)
			r.Patch("/members/{userId}", s.setMember)
			r.Delete("/members/{userId}", s.removeMember)
			r.Get("/search", s.search)

			r.Get("/apis", s.listAPIs)
			r.Post("/apis", s.createAPI)
			r.Post("/apis/import", s.importAPI)
			r.Get("/apis/{id}", s.getAPI)
			r.Get("/apis/{id}/operations", s.listOperations)
			r.Get("/apis/{id}/operation", s.getOperation)
			r.Put("/apis/{id}/operation", s.updateOperation)
			r.Get("/apis/{id}/lint", s.lintAPI)
			r.Get("/apis/{id}/changes", s.apiChanges)
			r.Post("/apis/{id}/publish", s.publishAPI)
			r.Post("/apis/{id}/discard", s.discardAPI)
			r.Get("/apis/{id}/docs", s.apiDocs)
			r.Get("/apis/{id}/spec", s.downloadSpec)

			r.Get("/collections", s.collections)
			r.Post("/collections", s.createCollection)
			r.Post("/collections/import", s.importCollection)
			r.Patch("/collections/{id}", s.renameCollection)
			r.Delete("/collections/{id}", s.deleteCollection)
			r.Get("/collections/{id}/settings", s.getCollectionSettings)
			r.Put("/collections/{id}/settings", s.putCollectionSettings)
			r.Get("/collections/{id}/export", s.exportCollection)
			r.Get("/requests/{id}/examples", s.listExamples)
			r.Post("/requests/{id}/examples", s.createExample)
			r.Delete("/examples/{id}", s.deleteExample)
			r.Post("/collections/{id}/run", s.runCollectionAPI)
			r.Get("/monitors", s.listMonitors)
			r.Post("/monitors", s.createMonitor)
			r.Patch("/monitors/{id}", s.updateMonitor)
			r.Delete("/monitors/{id}", s.deleteMonitor)
			r.Get("/monitors/{id}/runs", s.monitorRuns)
			r.Post("/monitors/{id}/run", s.runMonitorNow)
			r.Get("/cookies", s.listCookies)
			r.Delete("/cookies", s.deleteCookies)
			r.Post("/requests", s.createRequest)
			r.Get("/requests/{id}", s.getRequest)
			r.Put("/requests/{id}", s.updateRequest)
			r.Delete("/requests/{id}", s.deleteRequest)
			r.Post("/requests/{id}/send", s.sendRequest)
			r.Post("/oauth2/authorize", s.oauth2Authorize)
			r.Post("/oauth2/token", s.oauth2Token)

			r.Get("/environments", s.listEnvironments)
			r.Post("/environments", s.createEnvironment)
			r.Get("/environments/{id}/variables", s.listVariables)
			r.Patch("/environments/{id}", s.updateEnvironment)
			r.Delete("/environments/{id}", s.deleteEnvironment)
			r.Put("/environments/{id}/variables", s.saveVariables)
			r.Patch("/environments/{id}/variables", s.patchVariables)

			r.Get("/history", s.listHistory)
			r.Get("/history/{id}", s.getHistory)
			r.Delete("/history", s.clearHistory)

			r.Get("/mocks", s.listMocks)
			r.Post("/mocks", s.createMock)
			r.Patch("/mocks/{id}", s.updateMock)
			r.Delete("/mocks/{id}", s.deleteMock)
			r.Get("/mocks/calls", s.mockCalls)
			r.Get("/mocks/stream", s.mockStream)
		})
	})
	if s.cfg.StaticDir != "" {
		// Everything that isn't the API, sign-in or a mock server is the web UI.
		r.NotFound(webUI(s.cfg.StaticDir))
	}
	return r
}

func requestLog(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ww := middleware.NewWrapResponseWriter(w, r.ProtoMajor)
		start := time.Now()
		next.ServeHTTP(ww, r)
		if !strings.HasSuffix(r.URL.Path, "/stream") {
			slog.Info("http", "method", r.Method, "path", r.URL.Path, "status", ww.Status(), "ms", time.Since(start).Milliseconds())
		}
	})
}

// ----- principal -----

type Principal struct {
	Kind        string // user | token (admin token)
	IsAdmin     bool   // instance admin
	TokenID     string // admin token
	TokenName   string
	UserID      string
	Email       string
	Name        string
	Username    string
	Roles       []string
	Groups      []string
	Prefs       map[string]any
	WorkspaceID string
	MemberRole  string // owner | editor | viewer
	SessionHash []byte // set for cookie sessions
	KeyScopes   []string
	KeyID       string // the API key that made the call, when one did
	Client      string // "mcp" when the call comes through requara-cli mcp
	MonitorID   string // set when a monitor run acts as its creator
}

type ctxKey struct{}

func principal(r *http.Request) *Principal { return r.Context().Value(ctxKey{}).(*Principal) }

func (p *Principal) CanEdit() bool { return p.MemberRole == "owner" || p.MemberRole == "editor" }

// canPublish: editors whose roles or groups include a publisher group
// (REQUARA_PUBLISHER_GROUPS). Workspace owners can always publish.
func (s *Server) canPublish(p *Principal) bool {
	return p.MemberRole == "owner" ||
		(p.CanEdit() && auth.Matches(append(slices.Clone(p.Roles), p.Groups...), s.cfg.PublisherGroups))
}

const sessionCookie = "requara_session"

// adminTokenPrefix marks instance-wide admin API tokens.
const adminTokenPrefix = "sa_"

func hashToken(t string) []byte { h := sha256.Sum256([]byte(t)); return h[:] }

// identify works out who is calling: the session cookie, a desktop session
// token ("Bearer sd_…"), an API key ("Bearer rk_…") or an admin token
// ("Bearer sa_…"). It returns an HTTP status and message when nobody is.
func (s *Server) identify(r *http.Request) (*Principal, int, string) {
	ctx := r.Context()
	p := &Principal{Kind: "user"}
	var prefs []byte
	bearer, hasBearer := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	const userCols = `u.id, u.email, u.name, u.username, u.roles, u.groups, u.prefs, u.is_admin`
	scanUser := func(row pgx.Row, extra ...any) error {
		return row.Scan(append(extra, &p.UserID, &p.Email, &p.Name, &p.Username, &p.Roles, &p.Groups, &prefs, &p.IsAdmin)...)
	}
	switch {
	case hasBearer && strings.HasPrefix(bearer, adminTokenPrefix):
		err := s.db.QueryRow(ctx, `
			UPDATE admin_tokens SET last_used_at = now()
			WHERE hash = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())
			RETURNING id, name`, hashToken(bearer)).Scan(&p.TokenID, &p.TokenName)
		if err != nil {
			return nil, http.StatusUnauthorized, "Invalid, expired or revoked admin token"
		}
		p.Kind, p.IsAdmin = "token", true
		return p, 0, ""
	case hasBearer && strings.HasPrefix(bearer, "rk_"):
		var keyID string
		err := scanUser(s.db.QueryRow(ctx, `
			SELECT k.id, k.scopes, `+userCols+`
			FROM api_keys k JOIN users u ON u.id = k.user_id
			WHERE k.hash = $1 AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > now())
			  AND u.disabled_at IS NULL`, hashToken(bearer)), &keyID, &p.KeyScopes)
		if err != nil {
			return nil, http.StatusUnauthorized, "Invalid, expired or revoked API key"
		}
		if !keyAllows(p.KeyScopes, r) {
			return nil, http.StatusForbidden, "This API key doesn't have the scope for this call"
		}
		p.KeyID = keyID
		_, _ = s.db.Exec(ctx, `UPDATE api_keys SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')`, keyID)
	case hasBearer && strings.HasPrefix(bearer, desktopTokenPrefix):
		// Desktop app: same sessions table as the browser, but sent as a
		// header, so it needs no CSRF check.
		p.SessionHash = hashToken(bearer)
		err := scanUser(s.db.QueryRow(ctx, `
			SELECT `+userCols+` FROM sessions s JOIN users u ON u.id = s.user_id
			WHERE s.id_hash = $1 AND s.expires_at > now() AND u.disabled_at IS NULL`, p.SessionHash))
		if err != nil {
			return nil, http.StatusUnauthorized, "Your session ended. Sign in again."
		}
		_, _ = s.db.Exec(ctx, `UPDATE sessions SET last_seen_at = now() WHERE id_hash = $1 AND last_seen_at < now() - interval '1 minute'`, p.SessionHash)
	default:
		c, err := r.Cookie(sessionCookie)
		if err != nil {
			return nil, http.StatusUnauthorized, "Sign in required"
		}
		p.SessionHash = hashToken(c.Value)
		err = scanUser(s.db.QueryRow(ctx, `
			SELECT `+userCols+` FROM sessions s JOIN users u ON u.id = s.user_id
			WHERE s.id_hash = $1 AND s.expires_at > now() AND u.disabled_at IS NULL`, p.SessionHash))
		if err != nil {
			return nil, http.StatusUnauthorized, "Your session ended. Sign in again."
		}
		// CSRF: cookie-authenticated writes must come from our own app.
		if r.Method != http.MethodGet && r.Method != http.MethodHead && r.Header.Get("X-Requested-With") != "requara" {
			return nil, http.StatusForbidden, "Missing X-Requested-With header"
		}
		_, _ = s.db.Exec(ctx, `UPDATE sessions SET last_seen_at = now() WHERE id_hash = $1 AND last_seen_at < now() - interval '1 minute'`, p.SessionHash)
	}
	_ = json.Unmarshal(prefs, &p.Prefs)
	if p.Prefs == nil {
		p.Prefs = map[string]any{}
	}
	if isMCP(r) {
		p.Client = "mcp"
		if on, _ := p.Prefs["mcpAccess"].(bool); !on {
			return nil, http.StatusForbidden, mcpOffMessage
		}
	}
	return p, 0, ""
}

// mcpClientHeader is how requara-cli mcp tells the server a call comes
// through MCP. The per-user mcpAccess preference (off by default) decides
// whether such calls are let in. It is a preference, not a security
// boundary: API key scopes are.
const mcpClientHeader = "X-Requara-Client"

const mcpOffMessage = "MCP access is off for your account. Turn it on in Requara under Settings → MCP access."

func isMCP(r *http.Request) bool {
	return strings.EqualFold(strings.TrimSpace(r.Header.Get(mcpClientHeader)), "mcp")
}

// noWorkspaceOK lists the calls that work before someone belongs to a
// workspace: who am I, my own preferences, and creating or listing
// workspaces.
func noWorkspaceOK(r *http.Request) bool {
	switch r.URL.Path {
	case "/api/me", "/api/me/preferences", "/api/workspaces", "/api/instance":
		return true
	}
	return false
}

// authenticate lets in people (and their API keys) and picks the workspace
// the call is about.
func (s *Server) authenticate(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		p, status, msg := s.identify(r)
		if p == nil {
			httpError(w, status, msg)
			return
		}
		if p.Kind == "token" {
			httpError(w, http.StatusForbidden, "Admin tokens work only with /api/admin and /scim/v2")
			return
		}
		ctx := r.Context()
		// Workspace: the one the X-Workspace header names, which must be one
		// of the caller's own; without the header, the saved preference, then
		// the first membership.
		if want := strings.ToLower(strings.TrimSpace(r.Header.Get("X-Workspace"))); want != "" {
			err := s.db.QueryRow(ctx, `
				SELECT workspace_id, role FROM members
				WHERE user_id = $1 AND workspace_id::text = $2`, p.UserID, want).Scan(&p.WorkspaceID, &p.MemberRole)
			if errors.Is(err, pgx.ErrNoRows) {
				httpError(w, http.StatusForbidden, "You're not a member of that workspace")
				return
			}
			if err != nil {
				httpError(w, http.StatusInternalServerError, "Couldn't look up the workspace")
				return
			}
		} else {
			// A preference may name a workspace the person has since left:
			// fall back instead of locking them out.
			want, _ := p.Prefs["workspaceId"].(string)
			err := s.db.QueryRow(ctx, `
				SELECT workspace_id, role FROM members WHERE user_id = $1
				ORDER BY (workspace_id::text = $2) DESC, created_at LIMIT 1`, p.UserID, want).Scan(&p.WorkspaceID, &p.MemberRole)
			if err != nil && !noWorkspaceOK(r) {
				httpError(w, http.StatusForbidden, "You're not a member of any workspace")
				return
			}
		}
		r = r.WithContext(context.WithValue(ctx, ctxKey{}, p))
		if p.Client == "mcp" && r.Method != http.MethodGet && r.Method != http.MethodHead {
			s.auditMCP(w, r, p, next)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// auditMCP runs a change made through MCP. The handler's own audit row
// (request.updated, environment.created, monitor.run, …) is the record,
// marked with client=mcp. When the handler wrote none, this writes one row
// with the general action name instead: always for a send or a collection
// run (whose only handler rows, if any, are the variables its scripts set),
// and for any write that failed. A write that succeeded without a row of
// its own (deleting a missing id, changing preferences) adds none, as for
// any other client.
func (s *Server) auditMCP(w http.ResponseWriter, r *http.Request, p *Principal, next http.Handler) {
	audited := new(atomic.Bool)
	r = r.WithContext(context.WithValue(r.Context(), auditedKey{}, audited))
	ww := middleware.NewWrapResponseWriter(w, r.ProtoMajor)
	next.ServeHTTP(ww, r)
	if audited.Load() {
		return
	}
	status := ww.Status()
	if status == 0 {
		status = http.StatusOK
	}
	action, targetType, id, call := mcpAction(r.Method, r.URL.Path, p)
	outcome := "success"
	if status >= 400 {
		outcome = "failure"
	} else if !call {
		return
	}
	s.audit(r.Context(), r, p, auditEntry{
		Action: action, Outcome: outcome,
		TargetType: targetType, TargetID: id, WorkspaceID: p.WorkspaceID,
		Details: map[string]any{"client": "mcp", "method": r.Method, "path": r.URL.Path, "status": status},
	})
}

// mcpAction names the audit row for an MCP call to path, with the names the
// handlers use (request.sent, collection.imported,
// environment.variables_changed, …). call is true for a send or a run, which
// is audited even when it succeeds without a handler row.
func mcpAction(method, path string, p *Principal) (action, targetType, id string, call bool) {
	parts := strings.Split(strings.Trim(strings.TrimPrefix(path, "/api/"), "/"), "/")
	if parts[0] == "me" {
		// /me/preferences, /me/keys/{id}, /me/sessions/{id}: the person's own
		// account.
		what := "preferences"
		if len(parts) > 1 {
			what = parts[1]
		}
		return "account." + what + "_changed", "user", p.UserID, false
	}
	// Paths whose handlers use their own names (#523), so a failed call
	// shows under the same name as a successful one.
	switch {
	case parts[0] == "collections" && len(parts) == 2 && method == http.MethodPatch:
		return "collection.renamed", "collection", parts[1], false
	case parts[0] == "members" && len(parts) == 2 && parts[1] == "invite":
		// The handler labels the row with the invited email, which is in
		// the body or query, not the path; leave the id empty.
		if method == http.MethodDelete {
			return "invite.revoked", "invite", "", false
		}
		return "invite.created", "invite", "", false
	case parts[0] == "members" && len(parts) == 2 && method == http.MethodPatch:
		return "member.role_set", "user", parts[1], false
	case parts[0] == "members" && len(parts) == 2 && method == http.MethodDelete:
		// The handler writes member.left when people remove themselves.
		if parts[1] == p.UserID {
			return "member.left", "user", parts[1], false
		}
		return "member.removed", "user", parts[1], false
	case parts[0] == "admin" && len(parts) == 5 && parts[1] == "workspaces" && parts[3] == "members":
		// adminSetMember and adminRemoveMember (#545). The admin handler
		// writes member.removed even when admins remove themselves.
		switch method {
		case http.MethodPut:
			return "member.role_set", "user", parts[4], false
		case http.MethodDelete:
			return "member.removed", "user", parts[4], false
		}
	case parts[0] == "cookies" && method == http.MethodDelete:
		return "cookies.deleted", "cookie", "", false
	case parts[0] == "oauth2" && len(parts) == 2:
		// oauth2Token and oauth2Authorize write no audit row of their own:
		// they fetch a token for a request's auth and change no stored
		// data. A failed MCP call still gets one row, named for the step.
		return "oauth2." + parts[1] + "_requested", "oauth2", "", false
	}
	targetType = strings.TrimSuffix(parts[0], "s")
	verb := map[string]string{http.MethodPost: "created", http.MethodPut: "updated", http.MethodPatch: "updated", http.MethodDelete: "deleted"}[method]
	if len(parts) == 2 && parts[1] == "import" {
		return targetType + ".imported", targetType, "", false
	}
	if len(parts) > 1 {
		id = parts[1]
	}
	if len(parts) > 2 {
		switch parts[2] {
		case "send":
			return targetType + ".sent", targetType, id, true
		case "run":
			return targetType + ".run", targetType, id, true
		case "variables":
			return targetType + ".variables_changed", targetType, id, false
		case "examples":
			return "example.created", "example", "", false
		case "publish":
			return targetType + ".published", targetType, id, false
		case "discard":
			return targetType + ".discarded", targetType, id, false
		case "operation":
			return targetType + ".operation_updated", targetType, id, false
		}
	}
	return targetType + "." + verb, targetType, id, false
}

// adminOnly lets in instance admins (named in REQUARA_ADMIN_EMAILS) with
// their browser or desktop session, and admin tokens. API keys never work
// here, whatever their scope.
func (s *Server) adminOnly(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		p, status, msg := s.identify(r)
		if p == nil {
			httpError(w, status, msg)
			return
		}
		if p.KeyScopes != nil {
			httpError(w, http.StatusForbidden, "API keys can't use the admin API; use an admin token")
			return
		}
		if !p.IsAdmin {
			httpError(w, http.StatusForbidden, "Only instance admins can do this. Admins are listed in REQUARA_ADMIN_EMAILS on the server.")
			return
		}
		next.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), ctxKey{}, p)))
	})
}

// keyAllows maps API-key scopes to calls: sending needs runs:write,
// environments need environments:read or environments:write, reading History
// needs history:read (or metrics:read), and other reads and writes need
// collections:read or collections:write. Each scope stands on its own:
// collections:* gives no access to environments or to reading History;
// clearing History (DELETE /api/history) falls through to collections:write
// (#394; migration 00006 gave existing keys the matching scopes).
func keyAllows(scopes []string, r *http.Request) bool {
	if slices.Contains(scopes, "full access") {
		return true
	}
	path := r.URL.Path
	switch {
	case strings.HasPrefix(path, "/api/me/") && r.Method != http.MethodGet:
		return false
	case strings.HasSuffix(path, "/send") || (strings.HasPrefix(path, "/api/collections/") && strings.HasSuffix(path, "/run")):
		return slices.Contains(scopes, "runs:write")
	case strings.HasPrefix(path, "/api/history") && r.Method == http.MethodGet:
		return slices.Contains(scopes, "history:read") || slices.Contains(scopes, "metrics:read")
	case strings.HasPrefix(path, "/api/mocks/calls"):
		return slices.Contains(scopes, "metrics:read") || slices.Contains(scopes, "collections:read")
	case strings.HasPrefix(path, "/api/environments") && r.Method == http.MethodGet:
		return slices.Contains(scopes, "environments:read")
	case strings.HasPrefix(path, "/api/environments"):
		return slices.Contains(scopes, "environments:write")
	case r.Method == http.MethodGet:
		return slices.Contains(scopes, "collections:read")
	default:
		return slices.Contains(scopes, "collections:write")
	}
}

func sessionOnly(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if principal(r).SessionHash == nil {
			httpError(w, http.StatusForbidden, "Manage keys and sessions from the Requara app, not with an API key")
			return
		}
		next.ServeHTTP(w, r)
	})
}

func requireEdit(w http.ResponseWriter, p *Principal) bool {
	if !p.CanEdit() {
		httpError(w, http.StatusForbidden, "You have view-only access to this workspace")
		return false
	}
	return true
}

// ----- helpers -----

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func httpError(w http.ResponseWriter, status int, msg string) {
	writeJSON(w, status, map[string]string{"error": msg})
}

// maxJSONBody caps a JSON request body. Endpoints that take a request with
// files in it use maxRequestBody (requests.go) instead.
const maxJSONBody = 5 << 20

func readJSON(w http.ResponseWriter, r *http.Request, v any) bool {
	return readJSONLimit(w, r, v, maxJSONBody)
}

// readJSONLimit decodes a JSON body of at most max bytes. What does not
// decode is answered as decodeBody says.
func readJSONLimit(w http.ResponseWriter, r *http.Request, v any, max int64) bool {
	if status, msg := decodeBody(w, r, v, max); status != 0 {
		httpError(w, status, msg)
		return false
	}
	return true
}

// What a caller is told when the body did not arrive. The network error
// itself names the server's and the client's addresses, so it goes to the
// log and never into an answer.
const (
	bodyTooSlow  = "The request took too long to arrive"
	bodyCutShort = "The request was cut short before all of it arrived"
)

// bodyReader remembers the error that ended the reading of a body, so a body
// that did not arrive can be told from one that arrived and is not JSON.
type bodyReader struct {
	r   io.Reader
	err error
}

func (b *bodyReader) Read(p []byte) (int, error) {
	n, err := b.r.Read(p)
	if err != nil && err != io.EOF {
		b.err = err
	}
	return n, err
}

// decodeBody decodes a JSON body of at most max bytes into v. It returns 0,
// or the status and message to answer with:
//
//   - 413 for a body over max;
//   - 408 for a body that did not arrive within the server's read limit;
//   - 400 with a plain message for a body that could not be read for any
//     other reason (the connection closed or was reset);
//   - 400 with the decoder's message for a body that arrived and is not the
//     JSON that was asked for.
func decodeBody(w http.ResponseWriter, r *http.Request, v any, max int64) (status int, msg string) {
	body := &bodyReader{r: http.MaxBytesReader(w, r.Body, max)}
	err := json.NewDecoder(body).Decode(v)
	if err == nil {
		return 0, ""
	}
	if body.err != nil {
		return bodyReadFailure(r, body.err, fmt.Sprintf("The request is too large: it can be up to %d MB", max>>20))
	}
	switch {
	case errors.Is(err, io.EOF):
		return http.StatusBadRequest, "Invalid JSON: the body is empty"
	case errors.Is(err, io.ErrUnexpectedEOF):
		return http.StatusBadRequest, "Invalid JSON: the body ends before the JSON does"
	}
	return http.StatusBadRequest, "Invalid JSON: " + err.Error()
}

// trackBody makes r's body remember the error that ended its reading.
func trackBody(r *http.Request) *bodyReader {
	b := &bodyReader{r: r.Body}
	r.Body = struct {
		io.Reader
		io.Closer
	}{b, r.Body}
	return b
}

// parseForm parses r's form. It returns 0, or the status and message to
// answer with: those of bodyReadFailure for a form that did not arrive, and
// 400 with the parser's message for one that arrived and is not a form.
func parseForm(r *http.Request) (status int, msg string) {
	body := trackBody(r)
	err := r.ParseForm()
	if err == nil {
		return 0, ""
	}
	if body.err != nil {
		return bodyReadFailure(r, body.err, "The form is too large")
	}
	return http.StatusBadRequest, "Invalid form: " + err.Error()
}

// bodyReadFailure is the answer to a body that could not be read: tooLarge
// with 413 when it is over its limit, else a plain message, with err in the
// log only.
func bodyReadFailure(r *http.Request, err error, tooLarge string) (status int, msg string) {
	var tooBig *http.MaxBytesError
	if errors.As(err, &tooBig) {
		return http.StatusRequestEntityTooLarge, tooLarge
	}
	status, msg = http.StatusBadRequest, bodyCutShort
	var timeout interface{ Timeout() bool }
	if errors.Is(err, os.ErrDeadlineExceeded) || errors.As(err, &timeout) && timeout.Timeout() {
		status, msg = http.StatusRequestTimeout, bodyTooSlow
	}
	slog.Warn("request body not read", "method", r.Method, "path", r.URL.Path, "status", status, "err", err)
	return status, msg
}

func serverError(w http.ResponseWriter, err error) {
	slog.Error("request failed", "err", err)
	httpError(w, http.StatusInternalServerError, "Something went wrong on our side")
}

func notFound(err error) bool { return errors.Is(err, pgx.ErrNoRows) }

func ptr[T any](v T) *T { return &v }

// urlParam is a URL path parameter, unescaped: user ids such as
// "company:1234" arrive as "company%3A1234".
func urlParam(r *http.Request, name string) string {
	v := chi.URLParam(r, name)
	if u, err := url.PathUnescape(v); err == nil {
		return u
	}
	return v
}
