// Package config loads the backend's settings. Plain settings come from the
// environment; every secret comes from OpenBao, so none live in code or Git.
package config

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"strconv"
	"strings"

	"github.com/anilcharles/requara/server/api/internal/bao"
	"github.com/anilcharles/requara/server/api/internal/db"
)

type Config struct {
	Env                 string // dev | prod
	Addr                string // listen address, e.g. :8080
	FrontendURL         string // where the browser app lives
	PublicURL           string // where mock servers are reachable
	AllowPrivateNetwork bool   // let the request runner call localhost/private IPs (dev only)
	OrgName             string // organization shown on the sign-in page
	StaticDir           string // built web UI to serve at / (the Docker image sets it); empty = API only

	DatabaseURL string

	// Sign-in providers, in the order the sign-in screens list them.
	Providers []AuthProvider

	// Who may join: email domains ("*" = anyone the providers let in). People
	// with a pending invite or an existing account can always sign in.
	AllowedDomains []string

	// Who gets what, matched against the person's roles and groups from the
	// identity provider (exact name, or the last segment of a group path).
	AdminGroups     []string // become workspace owners
	PublisherGroups []string // may publish API versions

	// Instance admins: lower-cased emails from REQUARA_ADMIN_EMAILS,
	// REQUARA_ADMIN_EMAILS_FILE and OpenBao (see admins.go).
	Admins       []string
	AdminSources []AdminSource

	// DemoInvites: lower-cased emails from REQUARA_DEV_DEMO_INVITES. A dev
	// server (REQUARA_ENV=dev) invites them to the demo workspace as owners on
	// every start, unless they are members already (dev/fieldline.env).
	DemoInvites []string

	AuditRetentionDays int // 0 = keep forever

	// Backup before migrating an older schema: REQUARA_BACKUP_METHOD
	// (file, database or off; file in prod, off otherwise) and, for file,
	// REQUARA_BACKUP_DIR.
	BackupMethod, BackupDir string
	// REQUARA_BACKUP_KEEP: file backups to keep (default 5; 0 keeps all).
	BackupKeep int
	// For the s3 method: REQUARA_BACKUP_S3_* plus the keys from OpenBao
	// secret/requara/<env>/backup.
	BackupS3 db.S3Settings
	// For the sftp method: REQUARA_BACKUP_SFTP_* plus private_key and
	// known_hosts from OpenBao secret/requara/<env>/backup.
	BackupSFTP db.SFTPSettings

	SessionKey []byte

	S3Endpoint, S3AccessKey, S3SecretKey, S3Bucket string

	SMTPAddr, SMTPFrom string
}

func env(k, def string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return def
}

func readFile(path string) (string, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(string(b)), nil
}

// Load signs in to OpenBao with AppRole and reads secret/requara/<env>/*.
func Load(ctx context.Context) (*Config, *bao.Client, error) {
	c := &Config{
		Env:         env("REQUARA_ENV", "dev"),
		Addr:        env("REQUARA_ADDR", ":8080"),
		FrontendURL: strings.TrimRight(env("REQUARA_FRONTEND_URL", "http://localhost:5173"), "/"),
		PublicURL:   strings.TrimRight(env("REQUARA_PUBLIC_URL", "http://localhost:8080"), "/"),
		OrgName:     env("REQUARA_ORG_NAME", "Requara"),
		StaticDir:   os.Getenv("REQUARA_STATIC_DIR"),
	}
	c.BackupMethod, c.BackupDir = backupSettings(os.Getenv, c.Env)
	keep, err := backupKeep(os.Getenv)
	if err != nil {
		return nil, nil, err
	}
	c.BackupKeep = keep
	for _, e := range list(os.Getenv("REQUARA_DEV_DEMO_INVITES")) {
		c.DemoInvites = append(c.DemoInvites, strings.ToLower(e))
	}
	// REQUARA_SSO_DOMAINS is the older name.
	for _, d := range list(env("REQUARA_ALLOWED_DOMAINS", env("REQUARA_SSO_DOMAINS", "*"))) {
		c.AllowedDomains = append(c.AllowedDomains, strings.ToLower(d))
	}
	switch os.Getenv("REQUARA_ALLOW_PRIVATE_NETWORK") {
	case "true":
		c.AllowPrivateNetwork = true
	case "":
		// In dev, Send must reach the built-in mock servers on localhost.
		c.AllowPrivateNetwork = c.Env == "dev"
	}

	roleID, secretID, err := baoCredentials()
	if err != nil {
		return nil, nil, err
	}
	b, err := bao.New(ctx, env("BAO_ADDR", "http://127.0.0.1:8200"), roleID, secretID)
	if err != nil {
		return nil, nil, err
	}

	read := func(name string) (map[string]string, error) { return b.KV(ctx, "requara/"+c.Env+"/"+name) }
	pg, err := read("postgres")
	if err != nil {
		return nil, nil, err
	}
	s3, err := read("s3")
	if err != nil {
		return nil, nil, err
	}
	smtp, err := read("smtp")
	if err != nil {
		return nil, nil, err
	}
	sess, err := read("session")
	if err != nil {
		return nil, nil, err
	}

	if c.BackupMethod == db.BackupS3 {
		c.BackupS3 = backupS3Settings(os.Getenv)
		keys, err := read("backup")
		if err != nil {
			return nil, nil, fmt.Errorf("the s3 backup method reads its keys from OpenBao secret/requara/%s/backup: %w", c.Env, err)
		}
		c.BackupS3.AccessKey, c.BackupS3.SecretKey = keys["access_key"], keys["secret_key"]
	}
	if c.BackupMethod == db.BackupSFTP {
		s, err := backupSFTPSettings(os.Getenv)
		if err != nil {
			return nil, nil, err
		}
		keys, err := read("backup")
		if err != nil {
			return nil, nil, fmt.Errorf("the sftp backup method reads its key from OpenBao secret/requara/%s/backup: %w", c.Env, err)
		}
		s.PrivateKey, s.KnownHosts = keys["private_key"], keys["known_hosts"]
		c.BackupSFTP = s
	}

	c.DatabaseURL = pg["url"]
	c.S3Endpoint, c.S3AccessKey, c.S3SecretKey, c.S3Bucket = s3["endpoint"], s3["access_key"], s3["secret_key"], s3["bucket"]
	c.SMTPAddr, c.SMTPFrom = smtp["addr"], smtp["from"]
	c.SessionKey = []byte(sess["hash_key"])
	if len(c.SessionKey) < 32 {
		return nil, nil, fmt.Errorf("session hash_key in OpenBao is too short")
	}
	if err := c.loadProviders(read); err != nil {
		return nil, nil, err
	}
	// Optional, but only a missing secret is an empty list: SyncAdmins takes
	// admin rights away from everyone who is not listed, so a failed read
	// must not look like one (issue #971).
	admins, err := readOptional(read, c.Env, "admins", "can't tell who the instance admins are")
	if err != nil {
		return nil, nil, err
	}
	if err := c.loadAdmins(os.Getenv, os.ReadFile, admins, "secret/requara/"+c.Env+"/admins"); err != nil {
		return nil, nil, err
	}
	if len(c.Admins) == 0 {
		slog.Warn("no instance admins: set REQUARA_ADMIN_EMAILS or REQUARA_ADMIN_EMAILS_FILE to manage users, workspaces and the audit log")
	}
	c.AuditRetentionDays = 365
	if v := os.Getenv("REQUARA_AUDIT_RETENTION_DAYS"); v != "" {
		n, err := strconv.Atoi(v)
		if err != nil || n < 0 {
			return nil, nil, fmt.Errorf("REQUARA_AUDIT_RETENTION_DAYS must be a number of days (0 = forever)")
		}
		c.AuditRetentionDays = n
	}
	for _, p := range c.Providers {
		if p.Type == "email" && c.SMTPAddr == "" {
			return nil, nil, fmt.Errorf("the email sign-in provider needs SMTP: set addr in OpenBao secret/requara/%s/smtp", c.Env)
		}
	}
	return c, b, nil
}

// readOptional reads a secret that may not exist: nil when OpenBao has no such
// secret. Any other failure is an error that stops the start, because it says
// nothing about what the secret holds.
func readOptional(read func(string) (map[string]string, error), appEnv, name, problem string) (map[string]string, error) {
	s, err := read(name)
	if errors.Is(err, bao.ErrNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("%s, so the server does not start: the OpenBao policy must allow read on "+
			"secret/data/requara/%s/%s, even when that secret isn't used: %w", problem, appEnv, name, err)
	}
	return s, nil
}

// backupSettings reads REQUARA_BACKUP_METHOD and REQUARA_BACKUP_DIR. A
// production server dumps to /var/lib/requara/backups by default; a dev
// server (which may have no pg_dump) takes no backup unless asked.
func backupSettings(getenv func(string) string, appEnv string) (method, dir string) {
	method = strings.ToLower(strings.TrimSpace(getenv("REQUARA_BACKUP_METHOD")))
	if method == "" {
		method = "off"
		if appEnv == "prod" {
			method = "file"
		}
	}
	dir = getenv("REQUARA_BACKUP_DIR")
	if dir == "" {
		dir = "/var/lib/requara/backups"
	}
	return method, dir
}

// backupKeep reads REQUARA_BACKUP_KEEP: how many file backups to keep
// (default 5, 0 keeps them all).
func backupKeep(getenv func(string) string) (int, error) {
	v := strings.TrimSpace(getenv("REQUARA_BACKUP_KEEP"))
	if v == "" {
		return 5, nil
	}
	n, err := strconv.Atoi(v)
	if err != nil || n < 0 {
		return 0, fmt.Errorf("REQUARA_BACKUP_KEEP %q: use a whole number, 0 to keep every backup", v)
	}
	return n, nil
}

// backupSFTPSettings reads where the sftp backup method copies to. The key
// and known_hosts are not here: they come from OpenBao.
func backupSFTPSettings(getenv func(string) string) (db.SFTPSettings, error) {
	s := db.SFTPSettings{
		Host: strings.TrimSpace(getenv("REQUARA_BACKUP_SFTP_HOST")),
		User: strings.TrimSpace(getenv("REQUARA_BACKUP_SFTP_USER")),
		Dir:  strings.TrimSpace(getenv("REQUARA_BACKUP_SFTP_DIR")),
	}
	if p := strings.TrimSpace(getenv("REQUARA_BACKUP_SFTP_PORT")); p != "" {
		n, err := strconv.Atoi(p)
		if err != nil || n < 1 || n > 65535 {
			return s, fmt.Errorf("REQUARA_BACKUP_SFTP_PORT %q is not a port number", p)
		}
		s.Port = n
	}
	return s, nil
}

// backupS3Settings reads where the s3 backup method uploads to. The keys
// are not here: they come from OpenBao.
func backupS3Settings(getenv func(string) string) db.S3Settings {
	path, _ := strconv.ParseBool(getenv("REQUARA_BACKUP_S3_PATH_STYLE"))
	return db.S3Settings{
		Endpoint:  strings.TrimSpace(getenv("REQUARA_BACKUP_S3_ENDPOINT")),
		Region:    strings.TrimSpace(getenv("REQUARA_BACKUP_S3_REGION")),
		Bucket:    strings.TrimSpace(getenv("REQUARA_BACKUP_S3_BUCKET")),
		Prefix:    strings.TrimSpace(getenv("REQUARA_BACKUP_S3_PREFIX")),
		PathStyle: path,
	}
}
