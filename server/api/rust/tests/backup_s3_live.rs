//! The s3 backup against a real bucket (Go's TestS3BackupAgainstARealBucket). Runs only when
//! REQUARA_TEST_BACKUP_S3 is set (e.g. http://localhost:9000 for the dev SeaweedFS, keys in
//! REQUARA_TEST_BACKUP_S3_ACCESS_KEY and _SECRET_KEY). The dump is REQUARA_TEST_PG_DUMP when set,
//! else a stand-in that writes 18 MiB, so the upload takes two parts. The object is left in the
//! bucket requara-backups-test.

use requara_server::backup::Saver;
use requara_server::backup_s3::{self, S3Settings};
use requara_server::storage::S3;

#[tokio::test]
async fn s3_backup_against_a_real_bucket() {
    let Ok(ep) = std::env::var("REQUARA_TEST_BACKUP_S3") else {
        eprintln!("skipped: REQUARA_TEST_BACKUP_S3 is not set");
        return;
    };
    let key = |k: &str| std::env::var(k).unwrap_or_default();
    let s = S3Settings {
        endpoint: ep.clone(),
        region: "us-east-1".into(),
        bucket: "requara-backups-test".into(),
        prefix: "requara".into(),
        path_style: true,
        access_key: key("REQUARA_TEST_BACKUP_S3_ACCESS_KEY"),
        secret_key: key("REQUARA_TEST_BACKUP_S3_SECRET_KEY"),
    };
    let host = ep.split("://").nth(1).unwrap_or(&ep);
    // Makes the bucket when it is not there.
    let store = S3::new(
        host,
        &s.access_key,
        &s.secret_key,
        &s.bucket,
        ep.starts_with("https"),
    )
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut b = backup_s3::new(s).unwrap();
    b.pg_dump = match std::env::var("REQUARA_TEST_PG_DUMP") {
        Ok(bin) if !bin.is_empty() => bin,
        _ => {
            use std::os::unix::fs::PermissionsExt;
            let bin = dir.path().join("pg_dump");
            std::fs::write(&bin, "#!/bin/sh\nhead -c 18874368 /dev/urandom\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            bin.display().to_string()
        }
    };
    let name = format!("live_backup_v1_{}", std::process::id());
    let (place, _) = b
        .save(
            "postgres://requara@localhost:5433/requara",
            "requara",
            &name,
        )
        .await
        .unwrap();
    let object = place.strip_prefix("s3://requara-backups-test/").unwrap();
    let got = store.get(object).await.unwrap();
    assert!(
        got.len() >= 100,
        "object {place} is only {} bytes",
        got.len()
    );
    eprintln!("backup at {place} ({} bytes)", got.len());
    store.delete(object).await.unwrap();
}
