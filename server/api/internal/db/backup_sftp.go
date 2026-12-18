package db

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/url"
	"os"
	"os/exec"
	"path"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/crypto/ssh/knownhosts"
)

// BackupSFTP is the REQUARA_BACKUP_METHOD that copies the dump to a remote
// host over SFTP (SSH).
const BackupSFTP = "sftp"

// SFTPSettings say where the sftp backup goes. The private key and the
// known_hosts entry come from OpenBao (secret/requara/<env>/backup); the
// rest from REQUARA_BACKUP_SFTP_*.
type SFTPSettings struct {
	Host string
	Port int // 22 when 0
	User string
	Dir  string // remote directory; must exist. "" is the login directory.
	// PrivateKey is an OpenSSH or PEM private key without a passphrase.
	PrivateKey string
	// KnownHosts holds the server's host key in known_hosts format. Host-key
	// checking can't be turned off.
	KnownHosts string
}

// SFTPBackup streams a pg_dump custom-format archive to a remote host over
// SFTP. It writes <name>.dump.partial and renames it when the dump is
// complete, so a failed backup never looks like a finished one.
type SFTPBackup struct {
	SFTPSettings
	PgDump  string // pg_dump binary; "" finds it on PATH
	signer  ssh.Signer
	hostKey ssh.HostKeyCallback
	// hostKeyAlgos are the algorithms of the host's keys in known_hosts, so
	// the server offers one of those and not another key type it also has.
	hostKeyAlgos []string
}

func newSFTPBackup(s SFTPSettings) (SFTPBackup, error) {
	var missing []string
	if s.Host == "" {
		missing = append(missing, "REQUARA_BACKUP_SFTP_HOST")
	}
	if s.User == "" {
		missing = append(missing, "REQUARA_BACKUP_SFTP_USER")
	}
	if s.PrivateKey == "" || s.KnownHosts == "" {
		missing = append(missing, "private_key and known_hosts in OpenBao secret/requara/<env>/backup")
	}
	if len(missing) > 0 {
		return SFTPBackup{}, fmt.Errorf("the sftp backup method needs %s", strings.Join(missing, ", "))
	}
	if s.Port == 0 {
		s.Port = 22
	}
	signer, err := ssh.ParsePrivateKey([]byte(s.PrivateKey))
	if err != nil {
		return SFTPBackup{}, fmt.Errorf("sftp backup private_key: %w (a key with a passphrase is not supported)", err)
	}
	hk, algos, err := knownHostsCallback(s.KnownHosts, net.JoinHostPort(s.Host, strconv.Itoa(s.Port)))
	if err != nil {
		return SFTPBackup{}, err
	}
	return SFTPBackup{SFTPSettings: s, signer: signer, hostKey: hk, hostKeyAlgos: algos}, nil
}

// knownHost is one line of known_hosts.
type knownHost struct {
	marker string // "", "revoked" or "cert-authority"
	hosts  []string
	key    ssh.PublicKey
}

// appliesTo reports whether the line is about addr (normalized). A plain line
// names its hosts; a marked one may use patterns too (* and ?, ! to exclude),
// as ssh reads them. A revoked line covers the host on every port when it
// names no port, and every host when its name is hashed: which host that is, is
// not known here.
func (k knownHost) appliesTo(addr string) bool {
	about := []string{addr}
	if bare := withoutPort(addr); k.marker == "revoked" && bare != addr {
		about = append(about, bare)
	}
	found := false
	for _, h := range k.hosts {
		if slices.Contains(about, knownhosts.Normalize(h)) {
			found = true
			continue
		}
		if k.marker == "" {
			continue
		}
		if strings.HasPrefix(h, "|") {
			found = found || k.marker == "revoked"
			continue
		}
		pattern, not := strings.CutPrefix(h, "!")
		if not {
			if hostPattern(strings.ToLower(pattern), strings.ToLower(addr)) {
				return false
			}
			continue
		}
		for _, a := range about {
			found = found || hostPattern(strings.ToLower(pattern), strings.ToLower(a))
		}
	}
	return found
}

// withoutPort is the host of a normalized address: h for [h]:2222.
func withoutPort(addr string) string {
	if rest, ok := strings.CutPrefix(addr, "["); ok {
		if host, _, ok := strings.Cut(rest, "]:"); ok {
			return host
		}
	}
	return addr
}

// hostPattern matches s against a known_hosts pattern: * is any run of
// characters and ? is any one; everything else, brackets too, is itself.
func hostPattern(pattern, s string) bool {
	if pattern == "" {
		return s == ""
	}
	if pattern[0] == '*' {
		return hostPattern(pattern[1:], s) || s != "" && hostPattern(pattern, s[1:])
	}
	return s != "" && (pattern[0] == '?' || pattern[0] == s[0]) && hostPattern(pattern[1:], s[1:])
}

// knownHostsCallback accepts only a host key listed in text for the host
// (host names or [host]:port, as ssh-keyscan prints them; hashed entries
// are not supported) and not marked @revoked for it. Host certificates are not
// supported: a @cert-authority line for addr is an error. It also returns the
// host-key algorithms to ask addr for: those of its keys in text.
func knownHostsCallback(text, addr string) (ssh.HostKeyCallback, []string, error) {
	var trusted, revoked []knownHost
	want := knownhosts.Normalize(addr)
	rest := []byte(text)
	for len(rest) > 0 {
		marker, hosts, key, _, r, err := ssh.ParseKnownHosts(rest)
		if err == io.EOF {
			break
		}
		if err != nil {
			return nil, nil, fmt.Errorf("sftp backup known_hosts: %w", err)
		}
		rest = r
		k := knownHost{marker, hosts, key}
		switch marker {
		case "":
			trusted = append(trusted, k)
		case "revoked":
			revoked = append(revoked, k)
		case "cert-authority":
			if k.appliesTo(want) {
				return nil, nil, fmt.Errorf("sftp backup known_hosts: the @cert-authority line for %s can't be used: "+
					"host certificates are not supported; list the host's own key (ssh-keyscan prints it)", addr)
			}
		default:
			return nil, nil, fmt.Errorf("sftp backup known_hosts: marker @%s is not supported", marker)
		}
	}
	if len(trusted) == 0 {
		return nil, nil, errors.New("sftp backup known_hosts has no host key")
	}
	lists := func(lines []knownHost, addr string, key ssh.PublicKey) bool {
		for _, k := range lines {
			if bytes.Equal(k.key.Marshal(), key.Marshal()) && k.appliesTo(addr) {
				return true
			}
		}
		return false
	}
	var algos []string
	listed := false
	for _, k := range trusted {
		if !k.appliesTo(want) {
			continue
		}
		listed = true
		if !lists(revoked, want, k.key) {
			algos = append(algos, keyAlgos(k.key.Type())...)
		}
	}
	if listed && len(algos) == 0 {
		return nil, nil, fmt.Errorf("sftp backup known_hosts: every host key of %s is marked @revoked", addr)
	}
	return func(hostname string, remote net.Addr, key ssh.PublicKey) error {
		want := knownhosts.Normalize(hostname)
		if lists(revoked, want, key) {
			return fmt.Errorf("host key of %s is marked @revoked in known_hosts", hostname)
		}
		if !lists(trusted, want, key) {
			return fmt.Errorf("host key of %s is not in known_hosts", hostname)
		}
		return nil
	}, algos, nil
}

// keyAlgos are the signature algorithms a host key of type t can use.
func keyAlgos(t string) []string {
	if t == ssh.KeyAlgoRSA {
		return []string{ssh.KeyAlgoRSASHA512, ssh.KeyAlgoRSASHA256, ssh.KeyAlgoRSA}
	}
	return []string{t}
}

func (SFTPBackup) Method() string { return BackupSFTP }

func (b SFTPBackup) addr() string { return net.JoinHostPort(b.Host, strconv.Itoa(b.Port)) }

func (b SFTPBackup) Save(ctx context.Context, dbURL, source, name string) (string, string, error) {
	remote := path.Join(b.Dir, name+".dump")
	if b.Dir == "" {
		remote = name + ".dump"
	}
	where := fmt.Sprintf("sftp://%s@%s/%s", b.User, b.addr(), strings.TrimPrefix(remote, "/"))
	if strings.HasPrefix(remote, "/") {
		where = fmt.Sprintf("sftp://%s@%s%s", b.User, b.addr(), remote)
	}

	d := net.Dialer{Timeout: 30 * time.Second}
	conn, err := d.DialContext(ctx, "tcp", b.addr())
	if err != nil {
		return "", "", fmt.Errorf("sftp backup: connect to %s: %w", b.addr(), err)
	}
	sc, chans, reqs, err := ssh.NewClientConn(conn, b.addr(), &ssh.ClientConfig{
		User:              b.User,
		Auth:              []ssh.AuthMethod{ssh.PublicKeys(b.signer)},
		HostKeyCallback:   b.hostKey,
		HostKeyAlgorithms: b.hostKeyAlgos,
		Timeout:           30 * time.Second,
	})
	if err != nil {
		_ = conn.Close()
		return "", "", fmt.Errorf("sftp backup: ssh to %s: %w", b.addr(), err)
	}
	client := ssh.NewClient(sc, chans, reqs)
	defer client.Close()
	stop := context.AfterFunc(ctx, func() { _ = client.Close() })
	defer stop()
	fs, err := sftp.NewClient(client)
	if err != nil {
		return "", "", fmt.Errorf("sftp backup: start sftp on %s: %w", b.addr(), err)
	}
	defer fs.Close()

	tmp := remote + ".partial"
	f, err := fs.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_TRUNC)
	if err != nil {
		return "", "", fmt.Errorf("sftp backup: create %s on %s: %w", tmp, b.addr(), err)
	}
	if err := b.dump(ctx, dbURL, source, f); err != nil {
		_ = f.Close()
		_ = fs.Remove(tmp)
		return "", "", err
	}
	if err := f.Close(); err != nil {
		_ = fs.Remove(tmp)
		return "", "", fmt.Errorf("sftp backup: write %s: %w", where, err)
	}
	if err := fs.PosixRename(tmp, remote); err != nil {
		if err2 := fs.Rename(tmp, remote); err2 != nil {
			_ = fs.Remove(tmp)
			return "", "", fmt.Errorf("sftp backup: rename %s to %s: %w", tmp, remote, err2)
		}
	}
	port := ""
	if b.Port != 22 {
		port = fmt.Sprintf("-P %d ", b.Port)
	}
	return where, fmt.Sprintf("stop the server, download it (e.g. scp %s%s@%s:%s backup.dump), "+
		"then restore with: pg_restore --clean --if-exists --no-owner -d <database url> backup.dump; then start the previous image (e.g. :latest)",
		port, b.User, b.Host, remote), nil
}

// dump runs pg_dump into w.
func (b SFTPBackup) dump(ctx context.Context, dbURL, source string, w io.Writer) error {
	bin := b.PgDump
	if bin == "" {
		bin = "pg_dump"
	}
	u, err := url.Parse(dbURL)
	if err != nil {
		return err
	}
	env := os.Environ()
	if p, ok := u.User.Password(); ok {
		env = append(env, "PGPASSWORD="+p)
		u.User = url.User(u.User.Username())
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, "--format=custom", "--no-owner", "--dbname="+u.String())
	cmd.Env = env
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("pg_dump %s: %w", source, err)
	}
	_, copyErr := io.Copy(w, out)
	if copyErr != nil {
		cancel() // the upload failed: stop pg_dump
	}
	waitErr := cmd.Wait()
	if waitErr != nil && copyErr == nil {
		return fmt.Errorf("pg_dump %s: %w: %s", source, waitErr, strings.TrimSpace(stderr.String()))
	}
	if copyErr != nil {
		return fmt.Errorf("sftp backup: upload: %w", copyErr)
	}
	return nil
}
