package db

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"net/url"
	"os"
	"os/exec"
	"path"
	"strings"

	"github.com/minio/minio-go/v7"
	"github.com/minio/minio-go/v7/pkg/credentials"
)

// BackupS3 is the REQUARA_BACKUP_METHOD for S3-compatible object storage
// (AWS S3, SeaweedFS, R2).
const BackupS3 = "s3"

// S3Settings say where the s3 backup goes. The keys come from OpenBao
// (secret/requara/<env>/backup); the rest from REQUARA_BACKUP_S3_*.
type S3Settings struct {
	Endpoint  string // URL, e.g. https://s3.eu-west-1.amazonaws.com or http://seaweedfs:8333
	Region    string
	Bucket    string
	Prefix    string // key prefix, e.g. "requara/"
	PathStyle bool   // bucket in the path, not the host name (SeaweedFS)
	AccessKey string
	SecretKey string
}

// s3PartSize bounds the memory an upload of unknown length uses; nothing is
// written to disk (the root filesystem is read-only in Helm).
const s3PartSize = 16 << 20

// S3Backup streams a pg_dump custom-format archive straight to a bucket.
type S3Backup struct {
	S3Settings
	PgDump string // pg_dump binary; "" finds it on PATH
}

func newS3Backup(s S3Settings) (S3Backup, error) {
	var missing []string
	if s.Endpoint == "" {
		missing = append(missing, "REQUARA_BACKUP_S3_ENDPOINT")
	}
	if s.Bucket == "" {
		missing = append(missing, "REQUARA_BACKUP_S3_BUCKET")
	}
	if s.AccessKey == "" || s.SecretKey == "" {
		missing = append(missing, "access_key and secret_key in OpenBao secret/requara/<env>/backup")
	}
	if len(missing) > 0 {
		return S3Backup{}, fmt.Errorf("the s3 backup method needs %s", strings.Join(missing, ", "))
	}
	if _, err := endpointURL(s.Endpoint); err != nil {
		return S3Backup{}, err
	}
	return S3Backup{S3Settings: s}, nil
}

// endpointURL parses REQUARA_BACKUP_S3_ENDPOINT (https:// when no scheme is
// given). A path is refused rather than dropped: the bucket and key go in
// REQUARA_BACKUP_S3_BUCKET and REQUARA_BACKUP_S3_PREFIX.
func endpointURL(endpoint string) (*url.URL, error) {
	ep := endpoint
	if !strings.Contains(ep, "://") {
		ep = "https://" + ep
	}
	u, err := url.Parse(ep)
	if err != nil || u.Host == "" || (u.Scheme != "http" && u.Scheme != "https") {
		return nil, fmt.Errorf("REQUARA_BACKUP_S3_ENDPOINT %q is not an http(s) URL", endpoint)
	}
	if strings.Trim(u.Path, "/") != "" || u.RawQuery != "" {
		return nil, fmt.Errorf("REQUARA_BACKUP_S3_ENDPOINT %q has a path; give only scheme and host "+
			"(put the bucket in REQUARA_BACKUP_S3_BUCKET and folders in REQUARA_BACKUP_S3_PREFIX)", endpoint)
	}
	return u, nil
}

func (S3Backup) Method() string { return BackupS3 }

func (b S3Backup) client() (*minio.Client, error) {
	u, err := endpointURL(b.Endpoint)
	if err != nil {
		return nil, err
	}
	lookup := minio.BucketLookupDNS
	if b.PathStyle {
		lookup = minio.BucketLookupPath
	}
	return minio.New(u.Host, &minio.Options{
		Creds:        credentials.NewStaticV4(b.AccessKey, b.SecretKey, ""),
		Secure:       u.Scheme != "http",
		Region:       b.Region,
		BucketLookup: lookup,
	})
}

func (b S3Backup) Save(ctx context.Context, dbURL, source, name string) (string, string, error) {
	c, err := b.client()
	if err != nil {
		return "", "", err
	}
	key := path.Join(strings.Trim(b.Prefix, "/"), name+".dump")
	where := fmt.Sprintf("s3://%s/%s", b.Bucket, key)

	bin := b.PgDump
	if bin == "" {
		bin = "pg_dump"
	}
	u, err := url.Parse(dbURL)
	if err != nil {
		return "", "", err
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
	pr, pw := io.Pipe()
	cmd.Stdout = pw
	if err := cmd.Start(); err != nil {
		return "", "", fmt.Errorf("pg_dump %s: %w", source, err)
	}
	dumpErr := make(chan error, 1)
	go func() {
		err := cmd.Wait()
		if err != nil {
			err = fmt.Errorf("pg_dump %s: %w: %s", source, err, strings.TrimSpace(stderr.String()))
		}
		dumpErr <- err // before the upload sees it, so Save reports the cause
		// A failed dump aborts the upload, so no partial object is kept.
		_ = pw.CloseWithError(err)
	}()
	_, upErr := c.PutObject(ctx, b.Bucket, key, pr, -1, minio.PutObjectOptions{
		ContentType: "application/octet-stream",
		PartSize:    s3PartSize,
	})
	if upErr != nil {
		// When pg_dump failed first, its error is the cause; report that.
		select {
		case err := <-dumpErr:
			if err != nil {
				return "", "", err
			}
		default:
			cancel() // the upload failed first: stop pg_dump
			_ = pr.CloseWithError(upErr)
			<-dumpErr
		}
		return "", "", fmt.Errorf("upload backup to %s: %w", where, upErr)
	}
	if err := <-dumpErr; err != nil {
		return "", "", err
	}
	return where, fmt.Sprintf("stop the server, download %s (e.g. aws s3 cp --endpoint-url %s %s backup.dump), "+
		"then restore with: pg_restore --clean --if-exists --no-owner -d <database url> backup.dump; then start the previous image (e.g. :latest)",
		where, b.Endpoint, where), nil
}
