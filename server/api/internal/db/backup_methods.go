package db

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net/url"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"regexp"
	"sort"
	"strings"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// Backup is one way of keeping a copy of the database before a migration.
// New targets (object storage, a remote host) implement it and get a name in
// NewBackup.
type Backup interface {
	// Method is the REQUARA_BACKUP_METHOD value that selects it.
	Method() string
	// Save backs up database source as name. It returns where the backup
	// is and how to restore it, for the log.
	Save(ctx context.Context, dbURL, source, name string) (where, restore string, err error)
}

// Backup methods for REQUARA_BACKUP_METHOD.
const (
	BackupFile     = "file"     // pg_dump into a directory (a volume)
	BackupDatabase = "database" // a copy on the same Postgres server
	BackupOff      = "off"
)

// NewBackup returns the backup for method; nil for "off".
// keep is how many file backups to keep (0 keeps them all); s3 and sftp are
// used by those methods.
func NewBackup(method, dir string, keep int, s3 S3Settings, sftp SFTPSettings) (Backup, error) {
	switch method {
	case BackupSFTP:
		return newSFTPBackup(sftp)
	case BackupS3:
		return newS3Backup(s3)
	case BackupFile:
		if dir == "" {
			return nil, errors.New("REQUARA_BACKUP_DIR must be set for the file backup method")
		}
		return FileBackup{Dir: dir, Keep: keep}, nil
	case BackupDatabase:
		return DatabaseBackup{}, nil
	case BackupOff:
		return nil, nil
	}
	return nil, fmt.Errorf("REQUARA_BACKUP_METHOD %q: use %s, %s, %s, %s or %s", method, BackupFile, BackupDatabase, BackupS3, BackupSFTP, BackupOff)
}

// FileBackup writes a pg_dump custom-format archive to Dir. The server
// image ships pg_dump; Dir is a volume (compose) or a PersistentVolumeClaim
// (Helm).
type FileBackup struct {
	Dir    string
	PgDump string // pg_dump binary; "" finds it on PATH
	// Keep is how many backups of the database to keep in Dir; older ones
	// are deleted after a new one succeeds. 0 keeps them all.
	Keep int
}

func (FileBackup) Method() string { return BackupFile }

func (f FileBackup) Save(ctx context.Context, dbURL, source, name string) (string, string, error) {
	bin := f.PgDump
	if bin == "" {
		bin = "pg_dump"
	}
	if err := os.MkdirAll(f.Dir, 0o700); err != nil {
		return "", "", fmt.Errorf("backup directory: %w", err)
	}
	final := filepath.Join(f.Dir, name+".dump")
	tmp := final + ".partial"
	probe, err := os.Create(tmp)
	if err != nil {
		return "", "", fmt.Errorf("backup directory %s is not writable by this server (uid %d); "+
			"chown it to that user, or set REQUARA_BACKUP_METHOD: %w", f.Dir, os.Getuid(), err)
	}
	_ = probe.Close()
	// The password goes in the environment, not on the command line.
	u, err := url.Parse(dbURL)
	if err != nil {
		return "", "", err
	}
	env := os.Environ()
	if p, ok := u.User.Password(); ok {
		env = append(env, "PGPASSWORD="+p)
		u.User = url.User(u.User.Username())
	}
	cmd := exec.CommandContext(ctx, bin, "--format=custom", "--no-owner", "--file="+tmp, "--dbname="+u.String())
	cmd.Env = env
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		_ = os.Remove(tmp)
		return "", "", fmt.Errorf("pg_dump %s: %w: %s", source, err, strings.TrimSpace(stderr.String()))
	}
	if err := os.Rename(tmp, final); err != nil {
		return "", "", err
	}
	f.prune(source, final)
	return final, fmt.Sprintf("stop the server, then restore with: pg_restore --clean --if-exists --no-owner -d <database url> %s; then start the previous image (e.g. :latest)", final), nil
}

// backupFile matches the files FileBackup writes: <db>_backup_v<n>_<UTC time>.dump.
var backupFile = regexp.MustCompile(`^(.+)_backup_v\d+_(\d{14})\.dump$`)

// prune deletes the oldest backups of source beyond Keep. It runs only after
// newest was written, never deletes newest, and only logs failures: the new
// backup is what matters for the migration.
func (f FileBackup) prune(source, newest string) {
	if f.Keep <= 0 {
		return
	}
	entries, err := os.ReadDir(f.Dir)
	if err != nil {
		slog.Warn("could not list old backups", "dir", f.Dir, "err", err)
		return
	}
	type backup struct{ name, stamp string }
	var old []backup
	for _, e := range entries {
		m := backupFile.FindStringSubmatch(e.Name())
		if e.Type().IsRegular() && m != nil && isBackupOf(source, e.Name(), m) &&
			filepath.Join(f.Dir, e.Name()) != newest {
			old = append(old, backup{e.Name(), m[2]})
		}
	}
	// Newest first, by the timestamp in the name.
	sort.Slice(old, func(i, j int) bool {
		if old[i].stamp != old[j].stamp {
			return old[i].stamp > old[j].stamp
		}
		return old[i].name > old[j].name
	})
	for i := f.Keep - 1; i < len(old); i++ {
		p := filepath.Join(f.Dir, old[i].name)
		if err := os.Remove(p); err != nil {
			slog.Warn("could not delete old backup", "file", p, "err", err)
			continue
		}
		slog.Info("old backup deleted", "file", p, "keep", f.Keep)
	}
}

// isBackupOf reports whether file (matched by backupFile as m) is a backup
// of source. backupName shortens long names to fit 63 bytes.
func isBackupOf(source, file string, m []string) bool {
	if m[1] == source {
		return true
	}
	return len(strings.TrimSuffix(file, ".dump")) == 63 && strings.HasPrefix(source, m[1])
}

// DatabaseBackup copies the database to a new database on the same Postgres
// server (CREATE DATABASE … TEMPLATE). Postgres only copies a database
// nobody else is connected to, so another server still connected makes it
// fail. The database user needs CREATEDB.
type DatabaseBackup struct{}

func (DatabaseBackup) Method() string { return BackupDatabase }

func (DatabaseBackup) Save(ctx context.Context, dbURL, source, name string) (string, string, error) {
	if err := copyDatabase(ctx, dbURL, source, name); err != nil {
		return "", "", err
	}
	return "postgres database " + name + " on the same server",
		fmt.Sprintf("stop the server, then in psql (connected to another database such as postgres): "+
			"ALTER DATABASE %s RENAME TO %s; ALTER DATABASE %s RENAME TO %s; then start the previous image (e.g. :latest)",
			pgx.Identifier{source}.Sanitize(), pgx.Identifier{source + "_new"}.Sanitize(),
			pgx.Identifier{name}.Sanitize(), pgx.Identifier{source}.Sanitize()), nil
}

func copyDatabase(ctx context.Context, dbURL, source, target string) error {
	u, err := url.Parse(dbURL)
	if err != nil {
		return err
	}
	// Connect to the maintenance database: a database can't be copied while
	// we are connected to it.
	u.Path = path.Join("/", "postgres")
	admin, err := pgx.Connect(ctx, u.String())
	if err != nil {
		return fmt.Errorf("connect to the postgres database to take the backup: %w", err)
	}
	defer admin.Close(ctx)
	_, err = admin.Exec(ctx, `CREATE DATABASE `+pgx.Identifier{target}.Sanitize()+
		` TEMPLATE `+pgx.Identifier{source}.Sanitize())
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) && pgErr.Code == "55006" {
		return fmt.Errorf("copy %s to %s: other sessions are connected to %s (stop other Requara servers first): %w", source, target, source, err)
	}
	if err != nil {
		return fmt.Errorf("copy %s to %s: %w", source, target, err)
	}
	return nil
}
