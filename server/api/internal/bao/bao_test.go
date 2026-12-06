package bao

import (
	"context"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/testbao"
)

func client(t *testing.T) (*Client, *testbao.Fake) {
	t.Helper()
	fake := testbao.New(t)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel) // stops the renew loop
	c, err := New(ctx, fake.URL, testbao.RoleID, testbao.SecretID)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return c, fake
}

func TestLogin(t *testing.T) {
	c, fake := client(t)
	if fake.Logins() != 1 {
		t.Errorf("logins = %d, want 1", fake.Logins())
	}
	if tok := c.api.Token(); tok != "token-1" {
		t.Errorf("token = %q, want the one the login returned", tok)
	}
}

func TestLoginRefused(t *testing.T) {
	fake := testbao.New(t)
	_, err := New(context.Background(), fake.URL, testbao.RoleID, "wrong")
	if err == nil || !strings.Contains(err.Error(), "openbao approle login") {
		t.Fatalf("err = %v, want an approle login error", err)
	}
	if fake.Logins() != 0 {
		t.Errorf("logins = %d, want 0", fake.Logins())
	}
}

func TestLoginAgainTakesTheNewToken(t *testing.T) {
	c, fake := client(t)
	ttl, err := c.login(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if ttl != time.Hour {
		t.Errorf("ttl = %v, want the lease the server gave (1h)", ttl)
	}
	if fake.Logins() != 2 || c.api.Token() != "token-2" {
		t.Errorf("logins = %d, token = %q; want 2 and token-2", fake.Logins(), c.api.Token())
	}
}

func TestRenewLoopStopsWithItsContext(t *testing.T) {
	c, fake := client(t)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { c.renewLoop(ctx, time.Hour); close(done) }()
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("renewLoop kept running after its context was cancelled")
	}
	if fake.Logins() != 1 {
		t.Errorf("logins = %d: the loop signed in again before its wait was over", fake.Logins())
	}
}

// Issue #307: a token OpenBao no longer knows (restart, sleep past the renewal)
// gave 403 on every Transit call until the backend was restarted.
func TestTransitSignsInAgainWhenTheTokenIsRefused(t *testing.T) {
	c, fake := client(t)
	ctx := context.Background()
	fake.RevokeTokens()
	ct, err := c.Encrypt(ctx, "ws-new", "value") // a workspace created after the token went bad
	if err != nil {
		t.Fatalf("Encrypt: %v", err)
	}
	fake.RevokeTokens()
	out, ok, err := c.DecryptBatch(ctx, "ws-new", []string{ct})
	if err != nil || !ok[0] || out[0] != "value" {
		t.Fatalf("DecryptBatch out=%q ok=%v err=%v", out, ok, err)
	}
	if fake.Logins() != 3 {
		t.Errorf("logins = %d, want 3 (start, then one per refused token)", fake.Logins())
	}
}

func TestKV(t *testing.T) {
	c, fake := client(t)
	fake.SetSecret("requara/dev/app", map[string]any{"session_key": "abc", "port": 8080})
	got, err := c.KV(context.Background(), "requara/dev/app")
	if err != nil {
		t.Fatal(err)
	}
	if got["session_key"] != "abc" || got["port"] != "8080" {
		t.Errorf("got %v", got)
	}
}

func TestKVMissing(t *testing.T) {
	c, _ := client(t)
	_, err := c.KV(context.Background(), "requara/dev/nothing")
	if err == nil || !strings.Contains(err.Error(), "read secret/requara/dev/nothing") {
		t.Fatalf("err = %v, want one that names the path", err)
	}
}

func TestEncryptThenDecrypt(t *testing.T) {
	c, fake := client(t)
	ctx := context.Background()
	ct, err := c.Encrypt(ctx, "ws-1", "s3cret ✓")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(ct, "vault:v1:") || strings.Contains(ct, "s3cret") {
		t.Errorf("ciphertext = %q", ct)
	}
	if !fake.HasKey("ws-1") {
		t.Error("the transit key was not created before encrypting")
	}
	other, err := c.Encrypt(ctx, "ws-1", "second")
	if err != nil {
		t.Fatal(err)
	}
	out, ok, err := c.DecryptBatch(ctx, "ws-1", []string{ct, "not-ciphertext", other})
	if err != nil {
		t.Fatal(err)
	}
	if out[0] != "s3cret ✓" || !ok[0] || out[2] != "second" || !ok[2] {
		t.Errorf("out = %q ok = %v", out, ok)
	}
	if ok[1] || out[1] != "" {
		t.Errorf("an item that can't be decrypted must come back empty and not ok, got %q %v", out[1], ok[1])
	}
}

func TestDecryptBatchEmptyMakesNoCall(t *testing.T) {
	c, fake := client(t)
	fake.Fail("transit/", http.StatusBadRequest)
	out, ok, err := c.DecryptBatch(context.Background(), "ws-1", nil)
	if err != nil || len(out) != 0 || len(ok) != 0 {
		t.Errorf("out=%v ok=%v err=%v", out, ok, err)
	}
}

func TestDecryptBatchWhenTheKeyIsGone(t *testing.T) {
	c, fake := client(t)
	ctx := context.Background()
	ct, err := c.Encrypt(ctx, "ws-1", "value")
	if err != nil {
		t.Fatal(err)
	}
	fake.DropKey("ws-1") // a dev-mode OpenBao restart
	out, ok, err := c.DecryptBatch(ctx, "ws-1", []string{ct})
	if err != nil {
		t.Fatalf("a missing key is not an error for the whole call: %v", err)
	}
	if ok[0] || out[0] != "" {
		t.Errorf("out=%q ok=%v, want nothing readable", out, ok)
	}
}

func TestErrorAnswers(t *testing.T) {
	c, fake := client(t)
	ctx := context.Background()
	fake.Fail("transit/", http.StatusForbidden)
	if _, err := c.Encrypt(ctx, "ws-9", "x"); err == nil || !strings.Contains(err.Error(), "ensure transit key ws-9") {
		t.Errorf("Encrypt err = %v", err)
	}
	if _, _, err := c.DecryptBatch(ctx, "ws-9", []string{"vault:v1:eA=="}); err == nil || !strings.Contains(err.Error(), "transit decrypt") {
		t.Errorf("DecryptBatch err = %v", err)
	}
	// A key whose creation failed is not remembered as existing.
	fake.Fail("transit/", 0)
	if _, err := c.Encrypt(ctx, "ws-9", "x"); err != nil {
		t.Errorf("Encrypt after the failure cleared: %v", err)
	}
	// Creating the key worked but encrypting fails.
	fake.Fail("transit/encrypt/", http.StatusForbidden)
	if _, err := c.Encrypt(ctx, "ws-9", "x"); err == nil || !strings.Contains(err.Error(), "transit encrypt") {
		t.Errorf("Encrypt err = %v", err)
	}
}
