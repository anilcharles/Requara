package config

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func noCheckout() (string, error) { return "", errors.New("not a git repository") }

func writeCred(t *testing.T, dir, name, value string) string {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, name)
	if err := os.WriteFile(path, []byte(value+"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

// checkout makes <root>/server/api and moves the test into it, as the server runs there.
func checkout(t *testing.T) string {
	t.Helper()
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	api := filepath.Join(root, "server", "api")
	if err := os.MkdirAll(api, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Chdir(api)
	return root
}

func roleID(getenv func(string) string, mainCheckout func() (string, error)) (string, error) {
	return baoCredential(getenv, "role id", "BAO_ROLE_ID", "BAO_ROLE_ID_FILE", devRoleIDFile, mainCheckout)
}

func TestBaoCredentialFromThisCheckout(t *testing.T) {
	root := checkout(t)
	writeCred(t, filepath.Join(root, ".dev"), devRoleIDFile, "local-role")
	// The checkout that ran dev-up.sh never asks git.
	got, err := roleID(envMap(nil), func() (string, error) {
		t.Error("asked git although .dev/ is in this checkout")
		return "", nil
	})
	if err != nil || got != "local-role" {
		t.Fatalf("got %q, %v", got, err)
	}
}

func TestBaoCredentialFromTheMainCheckout(t *testing.T) {
	checkout(t) // a worktree: no .dev/ here
	main := t.TempDir()
	writeCred(t, filepath.Join(main, ".dev"), devRoleIDFile, "main-role")
	got, err := roleID(envMap(nil), func() (string, error) { return main, nil })
	if err != nil || got != "main-role" {
		t.Fatalf("got %q, %v", got, err)
	}
}

func TestBaoCredentialExplicitSettingsWin(t *testing.T) {
	root := checkout(t)
	writeCred(t, filepath.Join(root, ".dev"), devRoleIDFile, "local-role")
	main := t.TempDir()
	writeCred(t, filepath.Join(main, ".dev"), devRoleIDFile, "main-role")
	file := writeCred(t, t.TempDir(), "role", "file-role")
	git := func() (string, error) { return main, nil }

	got, err := roleID(envMap(map[string]string{"BAO_ROLE_ID_FILE": file}), git)
	if err != nil || got != "file-role" {
		t.Errorf("BAO_ROLE_ID_FILE: got %q, %v", got, err)
	}
	got, err = roleID(envMap(map[string]string{"BAO_ROLE_ID": "env-role", "BAO_ROLE_ID_FILE": file}), git)
	if err != nil || got != "env-role" {
		t.Errorf("BAO_ROLE_ID: got %q, %v", got, err)
	}
	// A file that was asked for and is missing is an error, not a reason to look elsewhere.
	_, err = roleID(envMap(map[string]string{"BAO_ROLE_ID_FILE": filepath.Join(main, "missing")}), git)
	if err == nil || !strings.Contains(err.Error(), "BAO_ROLE_ID_FILE") || !strings.Contains(err.Error(), "BAO_SECRET_ID_FILE") {
		t.Errorf("missing BAO_ROLE_ID_FILE: err = %v", err)
	}
}

func TestBaoCredentialNotFoundNamesBothVariables(t *testing.T) {
	checkout(t)
	main := t.TempDir()
	writeCred(t, filepath.Join(main, ".dev"), devSecretIDFile, "s3cr3t-value")
	for name, git := range map[string]func() (string, error){
		"no git":             noCheckout,
		"main without creds": func() (string, error) { return main, nil },
	} {
		_, err := roleID(envMap(nil), git)
		if err == nil {
			t.Fatalf("%s: no error", name)
		}
		msg := err.Error()
		for _, want := range []string{"openbao role id", "BAO_ROLE_ID_FILE", "BAO_SECRET_ID_FILE", filepath.Join("..", "..", ".dev", devRoleIDFile)} {
			if !strings.Contains(msg, want) {
				t.Errorf("%s: error %q doesn't mention %q", name, msg, want)
			}
		}
		if strings.Contains(msg, "s3cr3t-value") {
			t.Errorf("%s: error %q carries a credential", name, msg)
		}
	}
	// The main checkout's path is named when it was looked in.
	_, err := roleID(envMap(nil), func() (string, error) { return main, nil })
	if !strings.Contains(err.Error(), filepath.Join(main, ".dev", devRoleIDFile)) {
		t.Errorf("error %q doesn't name the main checkout's file", err)
	}
}

// A real repository with a real worktree: git says where the main checkout is.
func TestGitMainCheckoutFromAWorktree(t *testing.T) {
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("git is not installed")
	}
	base, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	main, wt := filepath.Join(base, "main"), filepath.Join(base, "wt")
	git := func(dir string, args ...string) {
		t.Helper()
		cmd := exec.Command("git", args...)
		cmd.Dir = dir
		cmd.Env = append(os.Environ(), "GIT_CONFIG_GLOBAL=/dev/null", "GIT_CONFIG_SYSTEM=/dev/null",
			"GIT_AUTHOR_NAME=t", "GIT_AUTHOR_EMAIL=t@example.com", "GIT_COMMITTER_NAME=t", "GIT_COMMITTER_EMAIL=t@example.com")
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}
	if err := os.MkdirAll(main, 0o755); err != nil {
		t.Fatal(err)
	}
	git(main, "init", "-q")
	git(main, "commit", "-q", "--allow-empty", "-m", "init")
	git(main, "worktree", "add", "-q", wt)
	writeCred(t, filepath.Join(main, ".dev"), devRoleIDFile, "main-role")
	writeCred(t, filepath.Join(main, ".dev"), devSecretIDFile, "main-secret")

	api := filepath.Join(wt, "server", "api")
	if err := os.MkdirAll(api, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Chdir(api)
	for _, k := range []string{"BAO_ROLE_ID", "BAO_SECRET_ID", "BAO_ROLE_ID_FILE", "BAO_SECRET_ID_FILE", "GIT_DIR", "GIT_WORK_TREE"} {
		t.Setenv(k, "")
		os.Unsetenv(k)
	}

	got, err := gitMainCheckout()
	if err != nil || got != main {
		t.Fatalf("gitMainCheckout() = %q, %v; want %q", got, err, main)
	}
	// The role id comes from the main checkout; the secret id never does: the
	// worktree has to have its own (bao-bootstrap.sh in its checkout).
	role, secret, err := baoCredentials()
	if err == nil || role != "" || secret != "" {
		t.Fatalf("baoCredentials() = %q, %q, %v; want no secret id from the main checkout", role, secret, err)
	}
	if strings.Contains(err.Error(), "main-secret") {
		t.Fatalf("error %q carries the secret id", err)
	}
	if !strings.Contains(err.Error(), "bao-bootstrap.sh") {
		t.Fatalf("error %q doesn't say how to get a secret id", err)
	}
	writeCred(t, filepath.Join(wt, "server", "api", "..", "..", ".dev"), devRoleIDFile, "wt-role")
	writeCred(t, filepath.Join(wt, "server", "api", "..", "..", ".dev"), devSecretIDFile, "wt-secret")
	role, secret, err = baoCredentials()
	if err != nil || role != "wt-role" || secret != "wt-secret" {
		t.Fatalf("with the worktree's own files: %q, %q, %v", role, secret, err)
	}
}

func TestGitMainCheckoutOutsideARepository(t *testing.T) {
	t.Chdir(t.TempDir())
	t.Setenv("GIT_CEILING_DIRECTORIES", filepath.Dir(os.TempDir()))
	t.Setenv("GIT_DIR", "")
	os.Unsetenv("GIT_DIR")
	if got, err := gitMainCheckout(); err == nil {
		t.Fatalf("gitMainCheckout() = %q outside a repository, want an error", got)
	}
}
