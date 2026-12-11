package config

import (
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The Rust server (server/api/rust) checks its sign-in provider parsing against
// the fixtures this test writes. Run it with -update after changing the rules:
//
//	cd server/api && go test ./internal/config -run TestExportProviderFixtures -update
var updateFixtures = flag.Bool("update", false, "rewrite server/api/rust/fixtures/auth/*.json")

type fixProduct struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

// fixProvider is config.AuthProvider with snake_case names (the Rust struct's
// field names) and empty lists as [], never null.
type fixProvider struct {
	ID               string     `json:"id"`
	Type             string     `json:"type"`
	Name             string     `json:"name"`
	ClientID         string     `json:"client_id"`
	ClientSecret     string     `json:"client_secret"`
	Scopes           []string   `json:"scopes"`
	Issuer           string     `json:"issuer"`
	DiscoveryURL     string     `json:"discovery_url"`
	SkipIssuerCheck  bool       `json:"skip_issuer_check"`
	RolesClaims      []string   `json:"roles_claims"`
	GroupsClaims     []string   `json:"groups_claims"`
	GitHubURL        string     `json:"github_url"`
	GitHubAPI        string     `json:"github_api"`
	AllowedOrgs      []string   `json:"allowed_orgs"`
	AccountURL       string     `json:"account_url"`
	Product          fixProduct `json:"product"`
	TrustEmail       bool       `json:"trust_email"`
	SAMLMetadataURL  string     `json:"saml_metadata_url"`
	SAMLMetadataFile string     `json:"saml_metadata_file"`
	SAMLSSOURL       string     `json:"saml_sso_url"`
	SAMLIdPEntityID  string     `json:"saml_idp_entity_id"`
	SAMLIdPCert      string     `json:"saml_idp_cert"`
	SAMLEntityID     string     `json:"saml_entity_id"`
	SAMLSPCertFile   string     `json:"saml_sp_cert_file"`
	SAMLSPKeyFile    string     `json:"saml_sp_key_file"`
	SAMLEmailAttrs   []string   `json:"saml_email_attrs"`
	SAMLNameAttrs    []string   `json:"saml_name_attrs"`
	SAMLGroupsAttrs  []string   `json:"saml_groups_attrs"`
}

type fixCase struct {
	Name      string            `json:"name"`
	Env       map[string]string `json:"env"`
	Secrets   map[string]string `json:"secrets"`
	Legacy    map[string]string `json:"legacy"`
	Providers []fixProvider     `json:"providers,omitempty"`
	Error     string            `json:"error,omitempty"`
}

type fixProductCase struct {
	Name    string     `json:"name"`
	URLs    []string   `json:"urls"`
	Product fixProduct `json:"product"`
}

func nz(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

func toFix(p AuthProvider) fixProvider {
	return fixProvider{
		ID: p.ID, Type: p.Type, Name: p.Name, ClientID: p.ClientID, ClientSecret: p.ClientSecret,
		Scopes: nz(p.Scopes), Issuer: p.Issuer, DiscoveryURL: p.DiscoveryURL, SkipIssuerCheck: p.SkipIssuerCheck,
		RolesClaims: nz(p.RolesClaims), GroupsClaims: nz(p.GroupsClaims),
		GitHubURL: p.GitHubURL, GitHubAPI: p.GitHubAPI, AllowedOrgs: nz(p.AllowedOrgs),
		AccountURL: p.AccountURL, Product: fixProduct{p.Product.ID, p.Product.Name}, TrustEmail: p.TrustEmail,
		SAMLMetadataURL: p.SAMLMetadataURL, SAMLMetadataFile: p.SAMLMetadataFile, SAMLSSOURL: p.SAMLSSOURL,
		SAMLIdPEntityID: p.SAMLIdPEntityID, SAMLIdPCert: p.SAMLIdPCert, SAMLEntityID: p.SAMLEntityID,
		SAMLSPCertFile: p.SAMLSPCertFile, SAMLSPKeyFile: p.SAMLSPKeyFile,
		SAMLEmailAttrs: nz(p.SAMLEmailAttrs), SAMLNameAttrs: nz(p.SAMLNameAttrs), SAMLGroupsAttrs: nz(p.SAMLGroupsAttrs),
	}
}

func providerCases() []fixCase {
	c := func(name string, env map[string]string, secrets map[string]string, legacy map[string]string) fixCase {
		return fixCase{Name: name, Env: env, Secrets: secrets, Legacy: legacy}
	}
	ids := func(ids string) map[string]string {
		env := map[string]string{"REQUARA_AUTH_PROVIDERS": ids}
		for _, id := range list(ids) {
			id = strings.ToLower(id)
			env[envKey(id, "TYPE")] = "saml"
			env[envKey(id, "METADATA_URL")] = "https://idp.example.com/metadata"
		}
		return env
	}
	cases := []fixCase{
		c("presets and generic", map[string]string{
			"REQUARA_AUTH_PROVIDERS":                "google, github,microsoft,company-sso",
			"REQUARA_AUTH_GOOGLE_CLIENT_ID":         "g",
			"REQUARA_AUTH_GITHUB_CLIENT_ID":         "gh",
			"REQUARA_AUTH_GITHUB_ALLOWED_ORGS":      "acme",
			"REQUARA_AUTH_MICROSOFT_CLIENT_ID":      "ms",
			"REQUARA_AUTH_COMPANY_SSO_CLIENT_ID":    "c",
			"REQUARA_AUTH_COMPANY_SSO_ISSUER":       "https://acme.okta.com/oauth2/default/",
			"REQUARA_AUTH_COMPANY_SSO_NAME":         "Acme SSO",
			"REQUARA_AUTH_COMPANY_SSO_GROUPS_CLAIM": "groups,teams",
		}, map[string]string{"google_client_secret": "from-openbao"}, nil),
		c("github enterprise and single-tenant microsoft", map[string]string{
			"REQUARA_AUTH_PROVIDERS":           "github,microsoft",
			"REQUARA_AUTH_GITHUB_CLIENT_ID":    "gh",
			"REQUARA_AUTH_GITHUB_URL":          "https://github.acme.com/",
			"REQUARA_AUTH_MICROSOFT_CLIENT_ID": "ms",
			"REQUARA_AUTH_MICROSOFT_TENANT":    "7f3c2e9a-0000-4000-8000-000000000000",
		}, nil, nil),
		c("legacy single provider", map[string]string{"REQUARA_OIDC_PROVIDER_NAME": "Acme SSO"}, nil,
			map[string]string{"issuer": "http://localhost:8081/realms/acme", "client_id": "requara-web", "client_secret": "s"}),
		c("error: nothing", map[string]string{}, nil, nil),
		c("error: no client id", map[string]string{"REQUARA_AUTH_PROVIDERS": "google"}, nil, nil),
		c("error: oidc no issuer", map[string]string{"REQUARA_AUTH_PROVIDERS": "okta", "REQUARA_AUTH_OKTA_CLIENT_ID": "x"}, nil, nil),
		c("error: bad type", map[string]string{"REQUARA_AUTH_PROVIDERS": "x", "REQUARA_AUTH_X_TYPE": "saml", "REQUARA_AUTH_X_CLIENT_ID": "x"}, nil, nil),
		c("product names", map[string]string{
			"REQUARA_AUTH_PROVIDERS":         "company,corp,okta,custom",
			"REQUARA_AUTH_COMPANY_ISSUER":    "http://localhost:8081/realms/acme",
			"REQUARA_AUTH_COMPANY_CLIENT_ID": "requara-web",
			"REQUARA_AUTH_CORP_TYPE":         "saml",
			"REQUARA_AUTH_CORP_METADATA_URL": "http://idp:8080/realms/acme/protocol/saml/descriptor",
			"REQUARA_AUTH_OKTA_ISSUER":       "https://acme.okta.com/oauth2/default",
			"REQUARA_AUTH_OKTA_CLIENT_ID":    "x",
			"REQUARA_AUTH_OKTA_NAME":         "Acme SSO",
			"REQUARA_AUTH_CUSTOM_ISSUER":     "https://id.internal.example/",
			"REQUARA_AUTH_CUSTOM_CLIENT_ID":  "x",
		}, nil, nil),
		c("error: email needs no client id, saml needs metadata", map[string]string{"REQUARA_AUTH_PROVIDERS": "email,corp", "REQUARA_AUTH_CORP_TYPE": "saml"}, nil, nil),
		c("error: sp cert without key", map[string]string{"REQUARA_AUTH_PROVIDERS": "corp", "REQUARA_AUTH_CORP_TYPE": "saml", "REQUARA_AUTH_CORP_METADATA_URL": "https://idp.example.com/metadata", "REQUARA_AUTH_CORP_SP_CERT_FILE": "/x.pem"}, nil, nil),
		c("error: unknown type", map[string]string{"REQUARA_AUTH_PROVIDERS": "x", "REQUARA_AUTH_X_TYPE": "ldap"}, nil, nil),
		c("error: duplicate prefix", ids("my-idp,google,my_idp"), nil, nil),
		c("corp twice", ids("corp,CORP"), nil, nil),
	}
	for _, in := range []string{"google", "github", "microsoft", "gitlab", "keycloak", "email", "sso", "corp", "company-sso", "my_idp", "okta2", "2fa", "a", "Okta", "COMPANY-SSO", strings.Repeat("a", 40)} {
		cases = append(cases, c("id "+in, ids(in), nil, nil))
	}
	for _, in := range []string{
		"my&idp", "a/b", "x?y", "a%20b", "a#b", "a.b", "a:b", "a=b", "a+b", "a\\b", "a\"b", "a'b", "a$b",
		"a\tb", "a\nb", "-corp", "_corp", "idé", "окта", strings.Repeat("a", 41),
	} {
		cases = append(cases, c("bad id "+in, ids("google,"+in), nil, nil))
	}
	return cases
}

func productCases() []fixProductCase {
	var out []fixProductCase
	for _, u := range [][]string{
		{"https://acme.okta.com/oauth2/default"}, {"https://acme.okta-emea.com"}, {"https://x.auth0.com"},
		{"https://login.microsoftonline.com/t/v2.0"}, {"https://sts.windows.net/t/"}, {"https://acme.ciamlogin.com/"},
		{"https://accounts.google.com"}, {"https://gitlab.com"}, {"https://idp.example.com/application/o/app/"},
		{"https://acme.zitadel.cloud"}, {"https://acme.onelogin.com"}, {"https://acme.jumpcloud.com"},
		{"https://acme.pingone.com"}, {"https://cognito-idp.eu-west-1.amazonaws.com/pool"}, {"https://sso.example.com/adfs/ls"},
		{"https://sso.example.com/dex"}, {"https://casdoor.example.com"}, {"https://fusionauth.example.com"},
		{"http://localhost:8081/realms/acme"}, {"https://idp.example.com/"}, {""}, {"not a url \x7f"},
		{"localhost:8081/realms/acme"}, {"https://idp.example.com/foo", "https://acme.okta.com"},
	} {
		out = append(out, fixProductCase{Name: strings.Join(u, " "), URLs: u, Product: fixProduct{}})
	}
	for i := range out {
		p := DetectProduct(out[i].URLs...)
		out[i].Product = fixProduct{p.ID, p.Name}
	}
	return out
}

func TestExportProviderFixtures(t *testing.T) {
	if !*updateFixtures {
		t.Skip("run with -update to rewrite the Rust fixtures")
	}
	var cases []fixCase
	for _, c := range providerCases() {
		if c.Env == nil {
			c.Env = map[string]string{}
		}
		getenv := func(k string) string { return c.Env[k] }
		ps, err := parseProviders(getenv, c.Secrets, c.Legacy)
		if err != nil {
			c.Error = err.Error()
		} else {
			for _, p := range ps {
				c.Providers = append(c.Providers, toFix(p))
			}
		}
		cases = append(cases, c)
	}
	write(t, "providers.json", cases)
	write(t, "products.json", productCases())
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
	if err := os.WriteFile(filepath.Join(dir, name), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}
