package db_test

import (
	"context"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/minio/minio-go/v7"
	"github.com/minio/minio-go/v7/pkg/credentials"
)

// TestS3BackupAgainstARealBucket runs only when REQUARA_TEST_BACKUP_S3 is
// set (e.g. http://localhost:9000 for the dev SeaweedFS, keys requara /
// requara-dev-s3), with a real pg_dump (REQUARA_TEST_PG_DUMP or on PATH).
// A throwaway SeaweedFS works too:
//
//	docker run -d --rm -p 127.0.0.1:19000:8333 chrislusf/seaweedfs server -s3 -dir=/data
//
// It leaves the object in the bucket so it can be restored by hand.
func TestS3BackupAgainstARealBucket(t *testing.T) {
	ep := os.Getenv("REQUARA_TEST_BACKUP_S3")
	if ep == "" {
		t.Skip("REQUARA_TEST_BACKUP_S3 is not set")
	}
	ctx := context.Background()
	s := db.S3Settings{
		Endpoint: ep, Region: "us-east-1", Bucket: "requara-backups-test", Prefix: "requara",
		PathStyle: true, AccessKey: os.Getenv("REQUARA_TEST_BACKUP_S3_ACCESS_KEY"), SecretKey: os.Getenv("REQUARA_TEST_BACKUP_S3_SECRET_KEY"),
	}
	c, err := minio.New(strings.TrimPrefix(ep, "http://"), &minio.Options{Creds: credentials.NewStaticV4(s.AccessKey, s.SecretKey, ""), Region: s.Region})
	if err != nil {
		t.Fatal(err)
	}
	if ok, _ := c.BucketExists(ctx, s.Bucket); !ok {
		if err := c.MakeBucket(ctx, s.Bucket, minio.MakeBucketOptions{Region: s.Region}); err != nil {
			t.Fatal(err)
		}
	}
	b, err := db.NewBackup(db.BackupS3, "", 0, s, db.SFTPSettings{})
	if err != nil {
		t.Fatal(err)
	}
	sb := b.(db.S3Backup)
	sb.PgDump = os.Getenv("REQUARA_TEST_PG_DUMP")
	latest, _ := db.LatestVersion()
	dbURL := olderDatabase(t, latest-1)
	where, err := db.BackupIfOlder(ctx, dbURL, sb, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	key := strings.TrimPrefix(where, "s3://"+s.Bucket+"/")
	info, err := c.StatObject(ctx, s.Bucket, key, minio.StatObjectOptions{})
	if err != nil {
		t.Fatal(err)
	}
	if info.Size < 100 {
		t.Errorf("object %s is only %d bytes", where, info.Size)
	}
	t.Logf("backup at %s (%d bytes)", where, info.Size)
}
