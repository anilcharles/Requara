package db_test

import (
	"context"
	"fmt"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/jackc/pgx/v5"
	"golang.org/x/crypto/ssh"
)

// TestSFTPBackupAgainstARealHost runs only when REQUARA_TEST_BACKUP_SFTP is
// set to host:port of an SSH server, with a real pg_dump on PATH (or
// REQUARA_TEST_PG_DUMP). REQUARA_TEST_BACKUP_SFTP_USER, _DIR, _KEY (a private
// key file) and _KNOWN_HOSTS (a known_hosts file) say how to log in. It
// leaves the dump on the host so it can be restored by hand.
func TestSFTPBackupAgainstARealHost(t *testing.T) {
	hp := os.Getenv("REQUARA_TEST_BACKUP_SFTP")
	if hp == "" {
		t.Skip("REQUARA_TEST_BACKUP_SFTP is not set")
	}
	host, portS, _ := strings.Cut(hp, ":")
	port, _ := strconv.Atoi(portS)
	key, err := os.ReadFile(os.Getenv("REQUARA_TEST_BACKUP_SFTP_KEY"))
	if err != nil {
		t.Fatal(err)
	}
	kh, err := os.ReadFile(os.Getenv("REQUARA_TEST_BACKUP_SFTP_KNOWN_HOSTS"))
	if err != nil {
		t.Fatal(err)
	}
	sb := liveSFTP(t, host, port, string(key), string(kh))
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	where, err := db.BackupIfOlder(context.Background(), dbURL, sb, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("backup at %s", where)
}

func liveSFTP(t *testing.T, host string, port int, key, knownHosts string) db.SFTPBackup {
	t.Helper()
	b, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, db.SFTPSettings{
		Host: host, Port: port, User: os.Getenv("REQUARA_TEST_BACKUP_SFTP_USER"), Dir: os.Getenv("REQUARA_TEST_BACKUP_SFTP_DIR"),
		PrivateKey: key, KnownHosts: knownHosts,
	})
	if err != nil {
		t.Fatal(err)
	}
	sb := b.(db.SFTPBackup)
	sb.PgDump = os.Getenv("REQUARA_TEST_PG_DUMP")
	return sb
}

// TestSFTPBackupFailureStopsTheMigration checks, against the same real host,
// that a wrong key, an unknown host key or an unreachable host makes Start
// fail before any migration runs. REQUARA_TEST_BACKUP_SFTP_WRONG_KEY is a
// private key file the host does not accept.
func TestSFTPBackupFailureStopsTheMigration(t *testing.T) {
	hp := os.Getenv("REQUARA_TEST_BACKUP_SFTP")
	if hp == "" {
		t.Skip("REQUARA_TEST_BACKUP_SFTP is not set")
	}
	host, portS, _ := strings.Cut(hp, ":")
	port, _ := strconv.Atoi(portS)
	read := func(env string) string {
		b, err := os.ReadFile(os.Getenv(env))
		if err != nil {
			t.Fatal(err)
		}
		return string(b)
	}
	key, wrong, kh := read("REQUARA_TEST_BACKUP_SFTP_KEY"), read("REQUARA_TEST_BACKUP_SFTP_WRONG_KEY"), read("REQUARA_TEST_BACKUP_SFTP_KNOWN_HOSTS")
	// The wrong key's public half stands in for a host key we don't trust.
	otherHost := fmt.Sprintf("[%s]:%d %s", host, port, publicOf(t, wrong))
	latest, _ := db.LatestVersion()
	for name, b := range map[string]db.SFTPBackup{
		"wrong key":        liveSFTP(t, host, port, wrong, kh),
		"unknown host key": liveSFTP(t, host, port, key, otherHost),
		"wrong host":       liveSFTP(t, "127.0.0.1", 1, key, "[127.0.0.1]:1 "+publicOf(t, key)),
	} {
		t.Run(name, func(t *testing.T) {
			dbURL := olderDatabase(t, latest-1)
			_, err := db.Start(context.Background(), dbURL, b)
			if err == nil || !strings.Contains(err.Error(), "not migrating") {
				t.Fatalf("Start = %v, want a backup failure that stops the migration", err)
			}
			t.Logf("%s: %v", name, err)
			c, err := pgx.Connect(context.Background(), dbURL)
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close(context.Background())
			var v int64
			if err := c.QueryRow(context.Background(), `SELECT max(version_id) FROM goose_db_version`).Scan(&v); err != nil {
				t.Fatal(err)
			}
			if v != latest-1 {
				t.Fatalf("schema version %d after the failed backup, want %d (unchanged)", v, latest-1)
			}
		})
	}
}

func publicOf(t *testing.T, private string) string {
	t.Helper()
	s, err := ssh.ParsePrivateKey([]byte(private))
	if err != nil {
		t.Fatal(err)
	}
	return strings.TrimSpace(string(ssh.MarshalAuthorizedKey(s.PublicKey())))
}
