//! The sftp backup against a real SSH server (Go's TestSFTPBackupAgainstARealHost). Runs only
//! when REQUARA_TEST_BACKUP_SFTP is set to its host:port; REQUARA_TEST_BACKUP_SFTP_USER, _DIR,
//! _KEY (a private key file) and _KNOWN_HOSTS (a known_hosts file) say how to log in. The dump
//! is REQUARA_TEST_PG_DUMP when set, else a stand-in that writes 18 MiB. It is left on the host.

use requara_server::backup::Saver;
use requara_server::backup_sftp::{self, SftpSettings};

#[tokio::test]
async fn sftp_backup_against_a_real_host() {
    let Ok(at) = std::env::var("REQUARA_TEST_BACKUP_SFTP") else {
        eprintln!("skipped: REQUARA_TEST_BACKUP_SFTP is not set");
        return;
    };
    let var = |k: &str| std::env::var(format!("REQUARA_TEST_BACKUP_SFTP_{k}")).unwrap_or_default();
    let (host, port) = at.rsplit_once(':').expect("host:port");
    let mut b = backup_sftp::new(SftpSettings {
        host: host.into(),
        port: port.parse().unwrap(),
        user: var("USER"),
        dir: var("DIR"),
        private_key: std::fs::read_to_string(var("KEY")).unwrap(),
        known_hosts: std::fs::read_to_string(var("KNOWN_HOSTS")).unwrap(),
    })
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    b.pg_dump = match std::env::var("REQUARA_TEST_PG_DUMP") {
        Ok(bin) if !bin.is_empty() => bin,
        _ => {
            use std::os::unix::fs::PermissionsExt;
            let bin = dir.path().join("pg_dump");
            std::fs::write(&bin, "#!/bin/sh\nhead -c 18874368 /dev/zero\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            bin.display().to_string()
        }
    };
    let name = format!("live_backup_v1_{}", std::process::id());
    let (place, _) = b
        .save("postgres://requara@localhost/requara", "requara", &name)
        .await
        .unwrap();
    eprintln!("backup at {place}");
}
