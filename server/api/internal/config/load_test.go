package config

import (
	"context"
	"net/http"
	"net/http/httptest"
	"net/http/httputil"
	"net/url"
	"slices"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/testbao"
)

// loadFrom is a stand-in OpenBao with what Load needs, and the environment that points to it.
func loadFrom(t *testing.T) *testbao.Fake {
	t.Helper()
	fake := testbao.New(t)
	fake.SetSecret("requara/prod/postgres", map[string]any{"url": "postgres://localhost/none"})
	fake.SetSecret("requara/prod/s3", map[string]any{"endpoint": "localhost:1"})
	fake.SetSecret("requara/prod/smtp", map[string]any{"addr": "localhost:1"})
	fake.SetSecret("requara/prod/session", map[string]any{"hash_key": strings.Repeat("k", 32)})
	for k, v := range map[string]string{
		"REQUARA_ENV": "prod", "BAO_ADDR": fake.URL, "BAO_MAX_RETRIES": "0",
		"BAO_ROLE_ID": testbao.RoleID, "BAO_SECRET_ID": testbao.SecretID,
		"REQUARA_BACKUP_METHOD": "off", "REQUARA_AUTH_PROVIDERS": "email",
		"REQUARA_ADMIN_EMAILS": "", "REQUARA_ADMIN_EMAILS_FILE": "",
	} {
		t.Setenv(k, v)
	}
	return fake
}

// Issue #971: a refused read looked like an empty list, and SyncAdmins then
// removed the admin flag from everyone who was listed only in OpenBao.
func TestLoadStopsWhenTheAdminListCannotBeRead(t *testing.T) {
	for _, status := range []int{http.StatusForbidden, http.StatusInternalServerError, http.StatusServiceUnavailable} {
		fake := loadFrom(t)
		fake.SetSecret("requara/prod/admins", map[string]any{"emails": "ana@acme.com"})
		fake.Fail("secret/data/requara/prod/admins", status)
		_, _, err := Load(context.Background())
		if err == nil || !strings.Contains(err.Error(), "read on secret/data/requara/prod/admins") {
			t.Errorf("HTTP %d: err = %v, want one that names the secret", status, err)
		}
	}
}

func TestLoadStopsWhenTheAnswerIsNoAnswer(t *testing.T) {
	for name, answer := range map[string]http.HandlerFunc{
		"timeout":         func(_ http.ResponseWriter, r *http.Request) { <-r.Context().Done() },
		"not a secret":    func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte("{}")) },
		"not JSON at all": func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte("<html>")) },
	} {
		t.Run(name, func(t *testing.T) {
			fake := loadFrom(t)
			target, err := url.Parse(fake.URL)
			if err != nil {
				t.Fatal(err)
			}
			rest := httputil.NewSingleHostReverseProxy(target)
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/v1/secret/data/requara/prod/admins" {
					answer(w, r)
					return
				}
				rest.ServeHTTP(w, r)
			}))
			defer srv.Close()
			t.Setenv("BAO_ADDR", srv.URL)
			t.Setenv("BAO_CLIENT_TIMEOUT", "3s")
			_, _, err = Load(context.Background())
			if err == nil || !strings.Contains(err.Error(), "read on secret/data/requara/prod/admins") {
				t.Errorf("err = %v, want one that names the secret", err)
			}
		})
	}
}

// The same for the secret of the sign-in providers, and only for the one in use.
func TestLoadStopsWhenTheProviderSecretCannotBeRead(t *testing.T) {
	const auth, oidc = "secret/data/requara/prod/auth", "secret/data/requara/prod/oidc"
	for _, c := range []struct{ providers, used, unused string }{
		{"okta", auth, oidc},
		{"", oidc, auth}, // the older single-provider settings
	} {
		t.Run(c.used, func(t *testing.T) {
			fake := loadFrom(t)
			t.Setenv("REQUARA_AUTH_PROVIDERS", c.providers)
			t.Setenv("REQUARA_AUTH_OKTA_ISSUER", "https://okta.example.test")
			t.Setenv("REQUARA_AUTH_OKTA_CLIENT_ID", "web")
			t.Setenv("REQUARA_OIDC_ISSUER", "https://okta.example.test")
			t.Setenv("REQUARA_OIDC_CLIENT_ID", "web")

			// No such secret: a public client, which has no client secret.
			fake.Fail(c.unused, http.StatusForbidden)
			cfg, _, err := Load(context.Background())
			if err != nil {
				t.Fatal(err)
			}
			if len(cfg.Providers) != 1 || cfg.Providers[0].ClientSecret != "" {
				t.Errorf("providers = %+v, want one without a client secret", cfg.Providers)
			}
			fake.Fail(c.used, http.StatusForbidden)
			if _, _, err := Load(context.Background()); err == nil || !strings.Contains(err.Error(), "read on "+c.used) {
				t.Errorf("err = %v, want one that names the secret", err)
			}
		})
	}
}

// These are not optional: a missing one stops the start too.
func TestLoadStopsWithoutARequiredSecret(t *testing.T) {
	for _, name := range []string{"postgres", "s3", "smtp", "session"} {
		for _, status := range []int{http.StatusNotFound, http.StatusForbidden} {
			fake := loadFrom(t)
			fake.Fail("secret/data/requara/prod/"+name, status)
			if _, _, err := Load(context.Background()); err == nil || !strings.Contains(err.Error(), "read secret/requara/prod/"+name) {
				t.Errorf("%s, HTTP %d: err = %v, want one that names the secret", name, status, err)
			}
		}
	}
}

func TestLoadAdminsFromOpenBao(t *testing.T) {
	fake := loadFrom(t)
	load := func(want ...string) {
		t.Helper()
		c, _, err := Load(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if !slices.Equal(c.Admins, want) {
			t.Errorf("admins = %v, want %v", c.Admins, want)
		}
	}
	load() // no such secret: no admins from OpenBao
	fake.SetSecret("requara/prod/admins", map[string]any{"emails": "ana@acme.com,ops@acme.com"})
	load("ana@acme.com", "ops@acme.com")
	// Taking a name off the list, or emptying it, is how an operator removes admins.
	fake.SetSecret("requara/prod/admins", map[string]any{"emails": "ops@acme.com"})
	load("ops@acme.com")
	fake.SetSecret("requara/prod/admins", map[string]any{"emails": ""})
	load()
}
