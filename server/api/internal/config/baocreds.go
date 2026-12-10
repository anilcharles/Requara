package config

import (
	"errors"
	"fmt"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// The two files bao-bootstrap.sh writes into the .dev/ folder of the checkout it runs in.
const (
	devRoleIDFile   = "approle-role-id"
	devSecretIDFile = "approle-secret-id"
)

// credsHint says what to set when the OpenBao credentials can't be found.
const credsHint = "set BAO_ROLE_ID_FILE and BAO_SECRET_ID_FILE to the two credential files " +
	"(dev: .dev/approle-role-id and .dev/approle-secret-id in the checkout where ./dev/scripts/dev-up.sh was run), " +
	"or BAO_ROLE_ID and BAO_SECRET_ID to their values; a git worktree gets its own secret id by running " +
	"./dev/scripts/bao-bootstrap.sh in its own checkout"

// baoCredential returns one OpenBao AppRole credential. The value variable
// (BAO_ROLE_ID) wins, then the file variable (BAO_ROLE_ID_FILE), then the dev
// file: .dev/<name> two folders up (the server runs in server/api), and for a
// git worktree the same file in the main checkout, where dev-up.sh wrote it.
// Pass noMainCheckout for a credential that must not be shared between
// checkouts (the secret id: each checkout gets its own from bao-bootstrap.sh).
// Errors and logs carry file paths, never the credential.
func baoCredential(getenv func(string) string, what, valueVar, fileVar, name string, mainCheckout func() (string, error)) (string, error) {
	if v := getenv(valueVar); v != "" {
		return v, nil
	}
	if path := getenv(fileVar); path != "" {
		v, err := readFile(path)
		if err != nil {
			return "", fmt.Errorf("openbao %s: %s: %w; %s", what, fileVar, err, credsHint)
		}
		return v, nil
	}

	local := filepath.Join("..", "..", ".dev", name)
	v, err := readFile(local)
	if err == nil {
		return v, nil
	}
	tried := []string{local}
	if root, gitErr := mainCheckout(); gitErr == nil && root != "" {
		shared := filepath.Join(root, ".dev", name)
		if !sameFile(local, shared) {
			if v, err := readFile(shared); err == nil {
				slog.Info("openbao "+what+" read from the main checkout", "file", shared)
				return v, nil
			}
			tried = append(tried, shared)
		}
	}
	return "", fmt.Errorf("openbao %s: not found (looked for %s); %s", what, strings.Join(tried, " and "), credsHint)
}

// noMainCheckout is the lookup for a credential that a checkout never takes from the main checkout.
func noMainCheckout() (string, error) { return "", errors.New("not looked up in the main checkout") }

func sameFile(a, b string) bool {
	absA, errA := filepath.Abs(a)
	absB, errB := filepath.Abs(b)
	return errA == nil && errB == nil && absA == absB
}

// gitMainCheckout asks git for the main checkout of the repository the
// working directory is in: the folder holding the shared .git directory,
// which every worktree of the repository points to.
func gitMainCheckout() (string, error) {
	out, err := exec.Command("git", "rev-parse", "--path-format=absolute", "--git-common-dir").Output()
	if err != nil {
		return "", err
	}
	common := strings.TrimSpace(string(out))
	if !filepath.IsAbs(common) || filepath.Base(common) != ".git" {
		return "", fmt.Errorf("no main checkout for git dir %q", common)
	}
	return filepath.Dir(common), nil
}

func baoCredentials() (roleID, secretID string, err error) {
	if roleID, err = baoCredential(os.Getenv, "role id", "BAO_ROLE_ID", "BAO_ROLE_ID_FILE", devRoleIDFile, gitMainCheckout); err != nil {
		return "", "", err
	}
	if secretID, err = baoCredential(os.Getenv, "secret id", "BAO_SECRET_ID", "BAO_SECRET_ID_FILE", devSecretIDFile, noMainCheckout); err != nil {
		return "", "", err
	}
	return roleID, secretID, nil
}
