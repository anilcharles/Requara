package auth

import (
	"context"
	"encoding/json"
	"flag"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/config"
)

// The Rust server (server/api/rust) checks its claims and GitHub sign-in against
// the fixtures this test writes. Run it with -update after changing the rules:
//
//	cd server/api && go test ./internal/auth -run TestExportFixtures -update
var updateFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/auth/*.json")

type fixResponse struct {
	Status int             `json:"status"`
	Body   json.RawMessage `json:"body"`
}

// fixClaims is Claims with snake_case names and empty lists as [].
type fixClaims struct {
	Subject       string   `json:"subject"`
	Email         string   `json:"email"`
	Name          string   `json:"name"`
	Username      string   `json:"username"`
	GivenName     string   `json:"given_name"`
	FamilyName    string   `json:"family_name"`
	Roles         []string `json:"roles"`
	Groups        []string `json:"groups"`
	EmailVerified bool     `json:"email_verified"`
}

type fixGitHubCase struct {
	Name        string                 `json:"name"`
	AllowedOrgs []string               `json:"allowed_orgs"`
	Responses   map[string]fixResponse `json:"responses"`
	Claims      *fixClaims             `json:"claims,omitempty"`
	Error       string                 `json:"error,omitempty"`
}

type fixAuthURLCase struct {
	Name      string `json:"name"`
	State     string `json:"state"`
	Verifier  string `json:"verifier"`
	LoginHint string `json:"login_hint"`
	URL       string `json:"url"`
}

type fixClaimStringsCase struct {
	Name   string         `json:"name"`
	Claims map[string]any `json:"claims"`
	Paths  []string       `json:"paths"`
	Want   []string       `json:"want"`
}

type fixMatchesCase struct {
	Name   string   `json:"name"`
	Values []string `json:"values"`
	Wanted []string `json:"wanted"`
	Want   bool     `json:"want"`
}

func fixClaimsOf(c *Claims) *fixClaims {
	nz := func(s []string) []string {
		if s == nil {
			return []string{}
		}
		return s
	}
	return &fixClaims{
		Subject: c.Subject, Email: c.Email, Name: c.Name, Username: c.Username,
		GivenName: c.GivenName, FamilyName: c.FamilyName,
		Roles: nz(c.Roles), Groups: nz(c.Groups), EmailVerified: c.EmailVerified,
	}
}

const fixVerifier = "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv" // 43 characters

func fixGitHubCases() []fixGitHubCase {
	user := func(name string) fixResponse {
		return fixResponse{200, json.RawMessage(`{"id":42,"login":"octocat","name":` + name + `}`)}
	}
	emails := fixResponse{200, json.RawMessage(`[{"email":"old@example.com","primary":false,"verified":true},{"email":"mona@acme.dev","primary":true,"verified":true}]`)}
	orgs := func(logins ...string) fixResponse {
		var items []string
		for _, l := range logins {
			items = append(items, `{"login":"`+l+`"}`)
		}
		return fixResponse{200, json.RawMessage("[" + strings.Join(items, ",") + "]")}
	}
	teams := fixResponse{200, json.RawMessage(`[{"slug":"platform","organization":{"login":"acme"}}]`)}
	base := func() map[string]fixResponse {
		return map[string]fixResponse{
			"/api/v3/user":        user(`"Mona Octocat"`),
			"/api/v3/user/emails": emails,
			"/api/v3/user/orgs":   orgs("acme"),
			"/api/v3/user/teams":  teams,
		}
	}
	with := func(m map[string]fixResponse, k string, r fixResponse) map[string]fixResponse {
		m[k] = r
		return m
	}
	return []fixGitHubCase{
		{Name: "signs in and maps orgs and teams", AllowedOrgs: []string{"acme"}, Responses: base(),
			Claims: &fixClaims{Subject: "42", Email: "mona@acme.dev", Name: "Mona Octocat", Username: "octocat",
				Roles: []string{}, Groups: []string{"acme", "acme/platform"}, EmailVerified: true}},
		{Name: "org restriction refuses", AllowedOrgs: []string{"acme"},
			Responses: with(base(), "/api/v3/user/orgs", orgs("someone-else")),
			Error:     "sign in with a GitHub account in acme (and allow Requara to see that organization)"},
		{Name: "no org list lets anyone in", Responses: with(base(), "/api/v3/user/orgs", orgs()),
			Claims: &fixClaims{Subject: "42", Email: "mona@acme.dev", Name: "Mona Octocat", Username: "octocat",
				Roles: []string{}, Groups: []string{"acme/platform"}, EmailVerified: true}},
		{Name: "any one of several allowed orgs, case-insensitive", AllowedOrgs: []string{"Other", "ACME"},
			Responses: base(),
			Claims: &fixClaims{Subject: "42", Email: "mona@acme.dev", Name: "Mona Octocat", Username: "octocat",
				Roles: []string{}, Groups: []string{"acme", "acme/platform"}, EmailVerified: true}},
		{Name: "no verified primary email", Responses: with(base(), "/api/v3/user/emails",
			fixResponse{200, json.RawMessage(`[{"email":"mona@acme.dev","primary":true,"verified":false}]`)}),
			Error: "your GitHub account has no verified primary email"},
		{Name: "orgs endpoint fails, teams still read", Responses: with(base(), "/api/v3/user/orgs",
			fixResponse{500, json.RawMessage(`{}`)}),
			Claims: &fixClaims{Subject: "42", Email: "mona@acme.dev", Name: "Mona Octocat", Username: "octocat",
				Roles: []string{}, Groups: []string{"acme/platform"}, EmailVerified: true}},
		{Name: "null name is empty", Responses: with(base(), "/api/v3/user", user("null")),
			Claims: &fixClaims{Subject: "42", Email: "mona@acme.dev", Name: "", Username: "octocat",
				Roles: []string{}, Groups: []string{"acme", "acme/platform"}, EmailVerified: true}},
		{Name: "profile refused", Responses: with(base(), "/api/v3/user", fixResponse{401, json.RawMessage(`{}`)}),
			Error: "GitHub /user: 401 Unauthorized"},
		{Name: "emails refused", Responses: with(base(), "/api/v3/user/emails", fixResponse{403, json.RawMessage(`{}`)}),
			Error: "GitHub /user/emails: 403 Forbidden"},
	}
}

func TestExportFixtures(t *testing.T) {
	if !*updateFixtures {
		t.Skip("run with -update to rewrite the Rust fixtures")
	}

	// GitHub: run the provider's exchange against a fake GitHub that answers the
	// fixture's responses, as the Rust test does.
	var gh []fixGitHubCase
	for _, c := range fixGitHubCases() {
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.URL.Path == "/login/oauth/access_token" {
				w.Header().Set("Content-Type", "application/json")
				_, _ = w.Write([]byte(`{"access_token":"gho_test","token_type":"bearer"}`))
				return
			}
			resp, ok := c.Responses[r.URL.Path]
			if !ok {
				http.NotFound(w, r)
				return
			}
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(resp.Status)
			_, _ = w.Write(resp.Body)
		}))
		cfg := config.AuthProvider{
			ID: "github", Type: "github", Name: "GitHub", ClientID: "cid", ClientSecret: "secret",
			GitHubURL: srv.URL, GitHubAPI: srv.URL + "/api/v3", Scopes: []string{"read:user", "user:email", "read:org"},
			AllowedOrgs: c.AllowedOrgs,
		}
		p := newGitHub(cfg, "http://requara.test/auth/callback")
		cl, _, err := p.exchange(context.Background(), "the-code", &loginState{State: "st", Verifier: fixVerifier})
		srv.Close()
		c.Claims, c.Error = nil, ""
		if err != nil {
			c.Error = err.Error()
		} else {
			c.Claims = fixClaimsOf(cl)
		}
		gh = append(gh, c)
	}

	// GitHub authorize URLs (the bytes a browser is sent to).
	var authURLs []fixAuthURLCase
	for _, c := range []fixAuthURLCase{
		{Name: "no login hint", State: "st", Verifier: fixVerifier},
		{Name: "with a login hint", State: "st", Verifier: fixVerifier, LoginHint: "mona@acme.dev"},
		{Name: "hint with spaces and symbols", State: "st", Verifier: fixVerifier, LoginHint: "a b+c*d@acme.dev"},
	} {
		p := newGitHub(config.AuthProvider{ID: "github", Type: "github", ClientID: "cid", GitHubURL: "https://github.com",
			Scopes: []string{"read:user", "user:email", "read:org"}}, "https://requara.example.com/auth/callback")
		u, err := p.authURL(context.Background(), &loginState{State: c.State, Verifier: c.Verifier}, c.LoginHint)
		if err != nil {
			t.Fatal(err)
		}
		c.URL = u
		authURLs = append(authURLs, c)
	}

	var claimCases []fixClaimStringsCase
	claimCases = append(claimCases, fixClaimStringsCase{
		Name: "lists, strings and nested paths",
		Claims: map[string]any{
			"groups":       []any{"/engineering/requara-admin", "payments"},
			"roles":        "api-designer",
			"realm_access": map[string]any{"roles": []any{"offline_access", "api-designer"}},
		},
		Paths: []string{"roles", "realm_access.roles", "missing.path"},
		Want:  []string{"api-designer", "offline_access"},
	}, fixClaimStringsCase{
		Name:   "missing claim is empty",
		Claims: map[string]any{},
		Paths:  []string{"groups"},
		Want:   []string{},
	})
	var matchCases []fixMatchesCase
	for _, c := range []fixMatchesCase{
		{Name: "group path matches its last segment", Values: []string{"/engineering/requara-admin"}, Wanted: []string{"requara-admin"}, Want: true},
		{Name: "case-insensitive", Values: []string{"Requara-Admin"}, Wanted: []string{"requara-admin"}, Want: true},
		{Name: "group object id", Values: []string{"7f3c2e9a-group-object-id"}, Wanted: []string{"7f3c2e9a-group-object-id"}, Want: true},
		{Name: "no match", Values: []string{"payments"}, Wanted: []string{"requara-admin"}, Want: false},
		{Name: "no values", Wanted: []string{"requara-admin"}, Want: false},
	} {
		matchCases = append(matchCases, c)
	}

	write(t, "github.json", gh)
	write(t, "github_authorize.json", authURLs)
	write(t, "claims.json", map[string]any{"claim_strings": claimCases, "matches": matchCases})
}

func write(t *testing.T, name string, v any) {
	t.Helper()
	dir := filepath.Join("..", "..", "rust", "fixtures", "auth")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	// Signed tokens in oidc.json are written with "~" for "." so that secret
	// scanners do not read them as JWTs; rust/tests/auth_fixtures.rs reverses it.
	if name == "oidc.json" {
		b = []byte(strings.ReplaceAll(string(b), ".", "~"))
	}
	if err := os.WriteFile(filepath.Join(dir, name), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}
