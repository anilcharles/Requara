// Package testbao is an httptest server that plays OpenBao for tests:
// AppRole login, KV v2 reads and Transit encrypt/decrypt. "Encryption" is
// base64 behind a "vault:v1:" prefix; it is a stand-in, not a cipher.
package testbao

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

const (
	RoleID   = "test-role"
	SecretID = "test-secret"
)

type Fake struct {
	URL string

	mu      sync.Mutex
	logins  int
	keys    map[string]bool
	secrets map[string]map[string]any // KV v2 path -> data
	fail    map[string]int            // path prefix -> HTTP status to answer with
	ttl     int
	revoked int // tokens token-1 … token-<revoked> are refused
}

// New starts the stand-in; it stops when the test ends.
func New(t testing.TB) *Fake {
	f := &Fake{keys: map[string]bool{}, secrets: map[string]map[string]any{}, fail: map[string]int{}, ttl: 3600}
	srv := httptest.NewServer(http.HandlerFunc(f.serve))
	t.Cleanup(srv.Close)
	f.URL = srv.URL
	return f
}

// Logins is how many AppRole logins succeeded.
func (f *Fake) Logins() int { f.mu.Lock(); defer f.mu.Unlock(); return f.logins }

// RevokeTokens makes every token issued so far invalid, as a restarted
// dev-mode OpenBao does; Transit keys are kept.
func (f *Fake) RevokeTokens() { f.mu.Lock(); defer f.mu.Unlock(); f.revoked = f.logins }

// HasKey reports whether a Transit key was created.
func (f *Fake) HasKey(name string) bool { f.mu.Lock(); defer f.mu.Unlock(); return f.keys[name] }

// DropKey forgets a Transit key, as a dev-mode OpenBao restart does.
func (f *Fake) DropKey(name string) { f.mu.Lock(); defer f.mu.Unlock(); delete(f.keys, name) }

// SetSecret stores a KV v2 secret at mount "secret".
func (f *Fake) SetSecret(path string, data map[string]any) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.secrets[path] = data
}

// Fail makes every call whose path (after /v1/) starts with prefix answer
// with status. Status 0 removes the rule.
func (f *Fake) Fail(prefix string, status int) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if status == 0 {
		delete(f.fail, prefix)
		return
	}
	f.fail[prefix] = status
}

// Seal is the ciphertext the stand-in gives for plaintext.
func Seal(plaintext string) string {
	return "vault:v1:" + base64.StdEncoding.EncodeToString([]byte(plaintext))
}

func (f *Fake) serve(w http.ResponseWriter, r *http.Request) {
	path := strings.TrimPrefix(r.URL.Path, "/v1/")
	f.mu.Lock()
	defer f.mu.Unlock()
	for prefix, status := range f.fail {
		if strings.HasPrefix(path, prefix) {
			writeErr(w, status, "stand-in told to fail "+prefix)
			return
		}
	}
	var in map[string]any
	if r.Body != nil {
		_ = json.NewDecoder(r.Body).Decode(&in)
	}
	if path == "auth/approle/login" {
		if in["role_id"] != RoleID || in["secret_id"] != SecretID {
			writeErr(w, http.StatusBadRequest, "invalid role or secret ID")
			return
		}
		f.logins++
		writeJSON(w, map[string]any{"auth": map[string]any{
			"client_token": fmt.Sprintf("token-%d", f.logins), "lease_duration": f.ttl, "renewable": true,
		}})
		return
	}
	var n int
	if _, err := fmt.Sscanf(r.Header.Get("X-Vault-Token"), "token-%d", &n); err != nil || n <= f.revoked {
		writeErr(w, http.StatusForbidden, "permission denied")
		return
	}
	switch {
	case strings.HasPrefix(path, "secret/data/"):
		data, ok := f.secrets[strings.TrimPrefix(path, "secret/data/")]
		if !ok {
			writeErr(w, http.StatusNotFound, "")
			return
		}
		writeJSON(w, map[string]any{"data": map[string]any{"data": data, "metadata": map[string]any{"version": 1}}})
	case strings.HasPrefix(path, "transit/keys/"):
		f.keys[strings.TrimPrefix(path, "transit/keys/")] = true
		w.WriteHeader(http.StatusNoContent)
	case strings.HasPrefix(path, "transit/encrypt/"):
		if !f.keys[strings.TrimPrefix(path, "transit/encrypt/")] {
			writeErr(w, http.StatusBadRequest, "encryption key not found")
			return
		}
		plain, _ := in["plaintext"].(string) // already base64, as Transit takes it
		writeJSON(w, map[string]any{"data": map[string]any{"ciphertext": "vault:v1:" + plain}})
	case strings.HasPrefix(path, "transit/decrypt/"):
		if !f.keys[strings.TrimPrefix(path, "transit/decrypt/")] {
			writeErr(w, http.StatusBadRequest, "encryption key not found")
			return
		}
		items, _ := in["batch_input"].([]any)
		results := make([]map[string]any, len(items))
		for i, it := range items {
			m, _ := it.(map[string]any)
			ct, _ := m["ciphertext"].(string)
			plain, ok := strings.CutPrefix(ct, "vault:v1:")
			if !ok {
				results[i] = map[string]any{"error": "invalid ciphertext: no prefix"}
				continue
			}
			results[i] = map[string]any{"plaintext": plain}
		}
		writeJSON(w, map[string]any{"data": map[string]any{"batch_results": results}})
	default:
		writeErr(w, http.StatusNotFound, "no handler for route "+path)
	}
}

func writeJSON(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(v)
}

func writeErr(w http.ResponseWriter, status int, msg string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	errs := []string{}
	if msg != "" {
		errs = append(errs, msg)
	}
	_ = json.NewEncoder(w).Encode(map[string]any{"errors": errs})
}
