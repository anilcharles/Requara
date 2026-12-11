package auth

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/rsa"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/go-jose/go-jose/v4"

	"github.com/anilcharles/requara/server/api/internal/config"
)

// The OIDC fixtures run the real provider against a fake identity provider
// whose discovery document, token, JWKS and userinfo the fixture describes.
// The ID tokens are signed once, at -update time, and stored with the JWKS.

const (
	fixOIDCIssuer = "https://idp.test"
	fixOIDCNonce  = "nonce-1"
	fixExp        = 4102444800 // 2100-01-01
)

type fixOIDCCase struct {
	Name            string         `json:"name"`
	SkipIssuerCheck bool           `json:"skip_issuer_check"`
	TrustEmail      bool           `json:"trust_email"`
	RolesClaims     []string       `json:"roles_claims"`
	GroupsClaims    []string       `json:"groups_claims"`
	TokenClaims     map[string]any `json:"token_claims"`
	// SigningAlgs is what the discovery document advertises (RS256 when empty).
	SigningAlgs []string `json:"signing_algs"`
	// SignAlg signs the ID token (RS256 when empty).
	SignAlg string `json:"sign_alg"`
	// ErrorOnly: the case is refused; the text of the refusal is not compared.
	ErrorOnly bool           `json:"error_only"`
	IDToken   *string        `json:"id_token"`
	Userinfo  map[string]any `json:"userinfo"`
	Claims    *fixClaims     `json:"claims,omitempty"`
	Error     string         `json:"error,omitempty"`
}

type fixOIDCFile struct {
	JWKS  json.RawMessage `json:"jwks"`
	Cases []fixOIDCCase   `json:"cases"`
}

type fixAuthorizeOIDC struct {
	Name      string `json:"name"`
	State     string `json:"state"`
	Nonce     string `json:"nonce"`
	Verifier  string `json:"verifier"`
	LoginHint string `json:"login_hint"`
	URL       string `json:"url"`
}

type fixLogout struct {
	Name       string `json:"name"`
	Discovered bool   `json:"discovered"`
	IDToken    string `json:"id_token"`
	ReturnTo   string `json:"return_to"`
	URL        string `json:"url"`
}

func algsOf(c fixOIDCCase) []string {
	if len(c.SigningAlgs) == 0 {
		return []string{"RS256"}
	}
	return c.SigningAlgs
}

// fixOIDCServer answers discovery, token, JWKS and userinfo for one case.
func fixOIDCServer(jwks []byte, c fixOIDCCase) *httptest.Server {
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		base := "http://" + r.Host
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/.well-known/openid-configuration":
			doc := map[string]any{
				"issuer":                                fixOIDCIssuer,
				"authorization_endpoint":                fixOIDCIssuer + "/authorize",
				"token_endpoint":                        base + "/token",
				"userinfo_endpoint":                     base + "/userinfo",
				"jwks_uri":                              base + "/jwks",
				"end_session_endpoint":                  fixOIDCIssuer + "/logout",
				"response_types_supported":              []string{"code"},
				"subject_types_supported":               []string{"public"},
				"id_token_signing_alg_values_supported": algsOf(c),
			}
			_ = json.NewEncoder(w).Encode(doc)
		case "/token":
			res := map[string]any{"access_token": "at", "token_type": "Bearer"}
			if c.IDToken != nil {
				res["id_token"] = *c.IDToken
			}
			_ = json.NewEncoder(w).Encode(res)
		case "/jwks":
			_, _ = w.Write(jwks)
		case "/userinfo":
			if c.Userinfo == nil {
				http.NotFound(w, r)
				return
			}
			_ = json.NewEncoder(w).Encode(c.Userinfo)
		default:
			http.NotFound(w, r)
		}
	}))
}

func fixOIDCProvider(base string, c fixOIDCCase) *oidcProvider {
	return newOIDC(config.AuthProvider{
		ID: "acme", Type: "oidc", Name: "Acme", ClientID: "cid", ClientSecret: "secret",
		Issuer: fixOIDCIssuer, DiscoveryURL: base, SkipIssuerCheck: c.SkipIssuerCheck, TrustEmail: c.TrustEmail,
		Scopes:       []string{"openid", "profile", "email"},
		RolesClaims:  c.RolesClaims,
		GroupsClaims: c.GroupsClaims,
	}, "http://requara.test/auth/callback")
}

func TestExportOIDCFixtures(t *testing.T) {
	if !*updateFixtures {
		t.Skip("run with -update to rewrite the Rust fixtures")
	}
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	ecKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub := jose.JSONWebKey{Key: &key.PublicKey, KeyID: "k1", Algorithm: string(jose.RS256), Use: "sig"}
	ecPub := jose.JSONWebKey{Key: &ecKey.PublicKey, KeyID: "k2", Algorithm: string(jose.ES256), Use: "sig"}
	jwks, err := json.Marshal(jose.JSONWebKeySet{Keys: []jose.JSONWebKey{pub, ecPub}})
	if err != nil {
		t.Fatal(err)
	}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: key},
		(&jose.SignerOptions{}).WithType("JWT").WithHeader("kid", "k1"))
	if err != nil {
		t.Fatal(err)
	}
	noKidSigner, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: key},
		(&jose.SignerOptions{}).WithType("JWT"))
	if err != nil {
		t.Fatal(err)
	}
	ecSigner, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: ecKey},
		(&jose.SignerOptions{}).WithType("JWT").WithHeader("kid", "k2"))
	if err != nil {
		t.Fatal(err)
	}
	sign := func(claims map[string]any, alg string) string {
		use := signer
		switch alg {
		case "ES256":
			use = ecSigner
		case "RS256-nokid":
			use = noKidSigner
		}
		payload := map[string]any{"iss": fixOIDCIssuer, "aud": "cid", "exp": fixExp, "iat": 1700000000}
		for k, v := range claims {
			payload[k] = v
		}
		b, _ := json.Marshal(payload)
		obj, err := use.Sign(b)
		if err != nil {
			t.Fatal(err)
		}
		s, err := obj.CompactSerialize()
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	str := func(s string) *string { return &s }
	people := map[string]any{"sub": "u1", "email": "ann@acme.dev", "email_verified": true, "name": "Ann Lee",
		"preferred_username": "ann", "given_name": "Ann", "family_name": "Lee", "nonce": fixOIDCNonce,
		"groups": []string{"eng", "eng"}, "roles": []string{"api-designer"}}
	withClaims := func(extra map[string]any) map[string]any {
		out := map[string]any{}
		for k, v := range people {
			out[k] = v
		}
		for k, v := range extra {
			out[k] = v
		}
		return out
	}
	roles := []string{"roles", "realm_access.roles"}
	groups := []string{"groups"}
	cases := []fixOIDCCase{
		{Name: "ID token and userinfo map to the claims", RolesClaims: roles, GroupsClaims: groups,
			TokenClaims: people, Userinfo: map[string]any{"groups": []string{"admins"}, "picture": "x"}},
		{Name: "email from userinfo when the ID token has none", GroupsClaims: groups,
			TokenClaims: map[string]any{"sub": "u2", "preferred_username": "bob", "nonce": fixOIDCNonce},
			Userinfo:    map[string]any{"email": "bob@acme.dev", "email_verified": true}},
		{Name: "unverified email is refused", GroupsClaims: groups,
			TokenClaims: withClaims(map[string]any{"email_verified": false}),
			Error:       "verify your email address with Acme first"},
		{Name: "trust_email does not override an email the provider marks unverified", TrustEmail: true, GroupsClaims: groups,
			TokenClaims: withClaims(map[string]any{"email_verified": false})},
		{Name: "Entra ID: the UPN is the email", GroupsClaims: groups,
			TokenClaims: map[string]any{"sub": "u3", "preferred_username": "ann@acme.onmicrosoft.com", "nonce": fixOIDCNonce}},
		{Name: "nonce mismatch is refused", GroupsClaims: groups,
			TokenClaims: withClaims(map[string]any{"nonce": "other"}), Error: "nonce mismatch"},
		{Name: "no id_token from the provider", GroupsClaims: groups, Error: "Acme sent no id_token"},
		{Name: "skip_issuer_check accepts another tenant's token", SkipIssuerCheck: true, GroupsClaims: groups,
			TokenClaims: withClaims(map[string]any{"iss": "https://tenant.test"})},
		{Name: "ES256 token from a provider that advertises ES256", GroupsClaims: groups,
			SigningAlgs: []string{"ES256"}, SignAlg: "ES256", TokenClaims: withClaims(nil)},
		{Name: "a token with two audiences is accepted", GroupsClaims: groups,
			TokenClaims: withClaims(map[string]any{"aud": []string{"other-client", "cid"}})},
		{Name: "a token without a kid verifies with the provider's keys", GroupsClaims: groups,
			SignAlg: "RS256-nokid", TokenClaims: withClaims(nil)},
		{Name: "an expired token without a kid is refused", GroupsClaims: groups,
			SignAlg: "RS256-nokid", TokenClaims: withClaims(map[string]any{"exp": 1000}), ErrorOnly: true},
	}
	for i := range cases {
		c := &cases[i]
		if c.TokenClaims != nil && c.Error != "Acme sent no id_token" {
			c.IDToken = str(sign(c.TokenClaims, c.SignAlg))
		}
		srv := fixOIDCServer(jwks, *c)
		p := fixOIDCProvider(srv.URL, *c)
		cl, _, err := p.exchange(context.Background(), "the-code", &loginState{State: "st", Nonce: fixOIDCNonce, Verifier: fixVerifier})
		srv.Close()
		c.Claims, c.Error = nil, ""
		if err != nil {
			c.Error = err.Error()
		} else {
			c.Claims = fixClaimsOf(cl)
		}
	}
	write(t, "oidc.json", fixOIDCFile{JWKS: jwks, Cases: cases})

	// Authorize URL and logout URL, after discovery as the Go provider does it.
	srv := fixOIDCServer(jwks, fixOIDCCase{})
	defer srv.Close()
	var authz []fixAuthorizeOIDC
	for _, c := range []fixAuthorizeOIDC{
		{Name: "no login hint", State: "st", Nonce: fixOIDCNonce, Verifier: fixVerifier},
		{Name: "with a login hint", State: "st", Nonce: fixOIDCNonce, Verifier: fixVerifier, LoginHint: "ann@acme.dev"},
	} {
		p := fixOIDCProvider(srv.URL, fixOIDCCase{GroupsClaims: []string{"groups"}})
		u, err := p.authURL(context.Background(), &loginState{State: c.State, Nonce: c.Nonce, Verifier: c.Verifier}, c.LoginHint)
		if err != nil {
			t.Fatal(err)
		}
		c.URL = u
		authz = append(authz, c)
	}
	write(t, "oidc_authorize.json", authz)

	var logout []fixLogout
	fresh := fixOIDCProvider(srv.URL, fixOIDCCase{})
	logout = append(logout, fixLogout{Name: "before the provider was reached", IDToken: "x.y.z",
		ReturnTo: "https://requara.example.com/login", URL: fresh.logoutURL("x.y.z", "https://requara.example.com/login")})
	reached := fixOIDCProvider(srv.URL, fixOIDCCase{})
	if _, err := reached.authURL(context.Background(), &loginState{State: "st", Nonce: fixOIDCNonce, Verifier: fixVerifier}, ""); err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct{ name, idToken, returnTo string }{
		{"with an ID token", "x.y.z", "https://requara.example.com/login"},
		{"without an ID token", "", "https://requara.example.com/login?next=/apis"},
	} {
		logout = append(logout, fixLogout{Name: c.name, Discovered: true, IDToken: c.idToken, ReturnTo: c.returnTo,
			URL: reached.logoutURL(c.idToken, c.returnTo)})
	}
	write(t, "oidc_logout.json", logout)
}
