package db_test

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/rsa"
	"encoding/pem"
	"net"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/crypto/ssh/knownhosts"
)

// sftpServer is an in-process SSH server that answers the sftp subsystem on
// the real filesystem, accepting one client key.
type sftpServer struct {
	addr       string
	knownHosts string // entry for its host key
	clientKey  string // PEM private key the server accepts
	writeFails bool   // refuse file writes
}

func newKey(t *testing.T) (ssh.Signer, string) {
	t.Helper()
	_, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	block, err := ssh.MarshalPrivateKey(priv, "")
	if err != nil {
		t.Fatal(err)
	}
	s, err := ssh.NewSignerFromKey(priv)
	if err != nil {
		t.Fatal(err)
	}
	return s, string(pem.EncodeToMemory(block))
}

func startSFTPServer(t *testing.T, readOnly bool) *sftpServer {
	t.Helper()
	hostKey, _ := newKey(t)
	client, clientPEM := newKey(t)
	cfg := &ssh.ServerConfig{PublicKeyCallback: func(_ ssh.ConnMetadata, k ssh.PublicKey) (*ssh.Permissions, error) {
		if string(k.Marshal()) == string(client.PublicKey().Marshal()) {
			return nil, nil
		}
		return nil, os.ErrPermission
	}}
	cfg.AddHostKey(hostKey)
	// A second host key of another type, not in known_hosts: like OpenSSH,
	// which has several. The client must ask for the listed one.
	rsaKey, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	rsaSigner, err := ssh.NewSignerFromKey(rsaKey)
	if err != nil {
		t.Fatal(err)
	}
	cfg.AddHostKey(rsaSigner)
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = l.Close() })
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go serveSFTP(c, cfg, readOnly)
		}
	}()
	addr := l.Addr().String()
	return &sftpServer{addr: addr, clientKey: clientPEM,
		knownHosts: knownhosts.Line([]string{knownhosts.Normalize(addr)}, hostKey.PublicKey())}
}

func serveSFTP(c net.Conn, cfg *ssh.ServerConfig, readOnly bool) {
	_, chans, reqs, err := ssh.NewServerConn(c, cfg)
	if err != nil {
		return
	}
	go ssh.DiscardRequests(reqs)
	for nc := range chans {
		ch, in, err := nc.Accept()
		if err != nil {
			continue
		}
		go func() {
			for r := range in {
				ok := r.Type == "subsystem" && string(r.Payload[4:]) == "sftp"
				_ = r.Reply(ok, nil)
				if ok {
					opts := []sftp.ServerOption{}
					if readOnly {
						opts = append(opts, sftp.ReadOnly())
					}
					s, _ := sftp.NewServer(ch, opts...)
					_ = s.Serve()
					_ = ch.Close()
				}
			}
		}()
	}
}

func (s *sftpServer) settings(t *testing.T, dir string) db.SFTPSettings {
	host, port, _ := net.SplitHostPort(s.addr)
	var p int
	for _, r := range port {
		p = p*10 + int(r-'0')
	}
	return db.SFTPSettings{Host: host, Port: p, User: "backup", Dir: dir, PrivateKey: s.clientKey, KnownHosts: s.knownHosts}
}

func sftpBackup(t *testing.T, s db.SFTPSettings, failDump bool) db.SFTPBackup {
	t.Helper()
	b, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, s)
	if err != nil {
		t.Fatal(err)
	}
	sb := b.(db.SFTPBackup)
	sb.PgDump = fakeStreamingPgDump(t, failDump)
	return sb
}

func TestSFTPBackupCopiesTheDumpToTheHost(t *testing.T) {
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	srv := startSFTPServer(t, false)
	dir := t.TempDir()
	where, err := db.BackupIfOlder(context.Background(), dbURL, sftpBackup(t, srv.settings(t, dir), false), time.Date(2026, 12, 6, 10, 0, 0, 0, time.UTC))
	if err != nil {
		t.Fatalf("BackupIfOlder: %v", err)
	}
	if !strings.HasPrefix(where, "sftp://backup@"+srv.addr+dir+"/") || !strings.HasSuffix(where, "_20261206100000.dump") {
		t.Fatalf("where = %q", where)
	}
	entries, _ := os.ReadDir(dir)
	if len(entries) != 1 || strings.HasSuffix(entries[0].Name(), ".partial") {
		t.Fatalf("remote dir = %v", entries)
	}
	got, _ := os.ReadFile(filepath.Join(dir, entries[0].Name()))
	if !strings.Contains(string(got), "PGDMP --format=custom --no-owner --dbname=") {
		t.Errorf("file = %q", got)
	}
	u, _ := url.Parse(dbURL)
	if p, ok := u.User.Password(); ok && p != "" {
		if strings.Contains(string(got), ":"+p+"@") {
			t.Error("the password is on pg_dump's command line")
		}
		if !strings.Contains(string(got), "pw="+p) {
			t.Error("PGPASSWORD not passed to pg_dump")
		}
	}
}

func TestFailedSFTPBackupStopsMigration(t *testing.T) {
	good := startSFTPServer(t, false)
	ro := startSFTPServer(t, true)
	other := startSFTPServer(t, false)
	for name, tc := range map[string]struct {
		srv      *sftpServer
		failDump bool
		edit     func(*db.SFTPSettings)
		want     string
	}{
		"dump":        {srv: good, failDump: true, want: "connection refused"},
		"write":       {srv: ro, want: "sftp backup: create"},
		"host key":    {srv: good, edit: func(s *db.SFTPSettings) { s.KnownHosts = other.knownHosts }, want: "not in known_hosts"},
		"client key":  {srv: good, edit: func(s *db.SFTPSettings) { s.PrivateKey = other.clientKey }, want: "unable to authenticate"},
		"unreachable": {srv: good, edit: func(s *db.SFTPSettings) { s.Port = 1 }, want: "connect to"},
	} {
		t.Run(name, func(t *testing.T) {
			latest, _ := db.LatestVersion()
			dbURL := olderDatabase(t, latest-1)
			dir := t.TempDir()
			s := tc.srv.settings(t, dir)
			if tc.edit != nil {
				tc.edit(&s)
			}
			pool, err := db.Start(context.Background(), dbURL, sftpBackup(t, s, tc.failDump))
			if err == nil {
				pool.Close()
				t.Fatal("Start should fail")
			}
			if !strings.Contains(err.Error(), "not migrating") || !strings.Contains(err.Error(), tc.want) {
				t.Errorf("error = %v", err)
			}
			if v, _ := version(t, dbURL); v != latest-1 {
				t.Errorf("schema was migrated to %d after a failed backup", v)
			}
			if entries, _ := os.ReadDir(dir); len(entries) != 0 {
				t.Errorf("left on the host: %v", entries)
			}
		})
	}
}

func TestSFTPBackupNeedsSettings(t *testing.T) {
	_, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, db.SFTPSettings{})
	if err == nil || !strings.Contains(err.Error(), "REQUARA_BACKUP_SFTP_HOST") || !strings.Contains(err.Error(), "OpenBao") {
		t.Errorf("err = %v", err)
	}
	srv := startSFTPServer(t, false)
	s := srv.settings(t, "/x")
	s.KnownHosts = "not a known_hosts line"
	if _, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, s); err == nil {
		t.Error("bad known_hosts: want an error")
	}
	s = srv.settings(t, "/x")
	s.PrivateKey = "nope"
	if _, err := db.NewBackup(db.BackupSFTP, "", 0, db.S3Settings{}, s); err == nil {
		t.Error("bad private key: want an error")
	}
}
