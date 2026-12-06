package db_test

import (
	"context"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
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
	b, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, db.SFTPSettings{
		Host: host, Port: port, User: os.Getenv("REQUARA_TEST_BACKUP_SFTP_USER"), Dir: os.Getenv("REQUARA_TEST_BACKUP_SFTP_DIR"),
		PrivateKey: string(key), KnownHosts: string(kh),
	})
	if err != nil {
		t.Fatal(err)
	}
	sb := b.(db.SFTPBackup)
	sb.PgDump = os.Getenv("REQUARA_TEST_PG_DUMP")
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	where, err := db.BackupIfOlder(context.Background(), dbURL, sb, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("backup at %s", where)
}
