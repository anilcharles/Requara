//! Go's backup_sftp_test.go: a real SSH/SFTP server (russh) on 127.0.0.1 writing into a
//! temporary directory, with a host key in known_hosts and a second host key of another type
//! that is not, as OpenSSH has several.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use russh::keys::ssh_key;
use russh::server::{Auth, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    FileAttributes, Handle, SftpHandle, SftpString, Status, StatusCode, Version,
};
use tokio::sync::Mutex;

use super::*;

fn ed25519() -> PrivateKey {
    let mut seed = [0u8; 32];
    rand::Rng::fill(&mut rand::rng(), &mut seed);
    PrivateKey::from(ssh_key::private::Ed25519Keypair::from_seed(&seed))
}

/// A key as ssh-keygen writes it.
fn keygen(args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("k");
    let out = std::process::Command::new("ssh-keygen")
        .arg("-q")
        .args(args)
        .arg("-f")
        .arg(&path)
        .output()
        .expect("ssh-keygen");
    assert!(out.status.success(), "ssh-keygen: {out:?}");
    std::fs::read_to_string(path).unwrap()
}

fn rsa_pem() -> String {
    keygen(&["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""])
}

fn openssh(k: &PrivateKey) -> String {
    k.to_openssh(ssh_key::LineEnding::LF).unwrap().to_string()
}

#[derive(Clone)]
struct Ssh {
    client: PublicKey,
    read_only: bool,
    /// How long the server takes to answer a write.
    slow: Duration,
    channels: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
}

impl russh::server::Handler for Ssh {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(if key.public_key.key_data() == self.client.key_data() {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.lock().await.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().await.remove(&id);
        match (name, channel) {
            ("sftp", Some(channel)) => {
                session.channel_success(id)?;
                let fs = Fs {
                    read_only: self.read_only,
                    slow: self.slow,
                    files: HashMap::new(),
                    next: 0,
                };
                russh_sftp::server::run(channel.into_stream(), fs).await;
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }
}

/// The SFTP calls the backup makes, on the local file system.
struct Fs {
    read_only: bool,
    slow: Duration,
    files: HashMap<Vec<u8>, std::fs::File>,
    next: u32,
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

fn path(p: &SftpString) -> PathBuf {
    PathBuf::from(p.to_string())
}

impl russh_sftp::server::Handler for Fs {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        _pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        if self.read_only {
            return Err(StatusCode::PermissionDenied);
        }
        let f = std::fs::File::create(path(&filename)).map_err(|_| StatusCode::Failure)?;
        self.next += 1;
        let handle = self.next.to_string().into_bytes();
        self.files.insert(handle.clone(), f);
        Ok(Handle {
            id,
            handle: SftpHandle::from(handle),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        use std::os::unix::fs::FileExt;
        tokio::time::sleep(self.slow).await;
        let f = self.files.get(handle.as_bytes());
        f.ok_or(StatusCode::Failure)?
            .write_all_at(&data, offset)
            .map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.files.remove(handle.as_bytes());
        Ok(ok(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, Self::Error> {
        std::fs::rename(path(&oldpath), path(&newpath)).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        std::fs::remove_file(path(&filename)).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(ok(id))
    }
}

struct TestServer {
    addr: String,
    host_key: String,
    client_key: String,
}

/// A server that takes only client_key (PEM or OpenSSH text), with a listed ed25519 host key
/// and an RSA host key that is not listed.
async fn start(read_only: bool, client_key: String) -> TestServer {
    start_slow(read_only, client_key, Duration::ZERO).await
}

async fn start_slow(read_only: bool, client_key: String, slow: Duration) -> TestServer {
    let host = ed25519();
    let rsa_host = russh::keys::decode_secret_key(&rsa_pem(), None).unwrap();
    let client = russh::keys::decode_secret_key(&client_key, None).unwrap();
    let host_key = host.public_key().to_openssh().unwrap();
    let config = Arc::new(russh::server::Config {
        keys: vec![rsa_host, host],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let ssh = Ssh {
        client: client.public_key().clone(),
        read_only,
        slow,
        channels: Default::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (config, ssh) = (config.clone(), ssh.clone());
            tokio::spawn(async move {
                if let Ok(s) = russh::server::run_stream(config, sock, ssh).await {
                    let _ = s.await;
                }
            });
        }
    });
    TestServer {
        addr,
        host_key,
        client_key,
    }
}

impl TestServer {
    fn settings(&self, dir: &Path) -> SftpSettings {
        let (host, port) = self.addr.rsplit_once(':').unwrap();
        SftpSettings {
            host: host.into(),
            port: port.parse().unwrap(),
            user: "backup".into(),
            dir: dir.display().to_string(),
            private_key: self.client_key.clone(),
            known_hosts: self.lists(&self.host_key),
        }
    }

    /// A known_hosts line giving this server's address the key.
    fn lists(&self, key: &str) -> String {
        format!("{} {key}\n", normalize(&self.addr))
    }
}

/// A pg_dump stand-in: the script's body runs with the arguments in "$@".
fn pg_dump(dir: &Path, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("pg_dump");
    std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin.display().to_string()
}

const DUMP: &str = r#"printf 'PGDMP %s\n' "$*" "pw=$PGPASSWORD""#;

fn files(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap();
    entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// An OpenSSH ed25519 key and an RSA key in PEM both sign in, and the dump arrives whole.
#[tokio::test]
async fn the_dump_is_copied_to_the_host() {
    for client_key in [openssh(&ed25519()), rsa_pem()] {
        let srv = start(false, client_key).await;
        let (remote, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut b = new(srv.settings(remote.path())).unwrap();
        b.pg_dump = pg_dump(bins.path(), DUMP);
        let name = "app_backup_v5_20261206100000";
        let url = "postgres://u:secret@h/app";
        let (place, restore) = b.save(url, "app", name).await.unwrap();
        let dir = remote.path().display();
        assert_eq!(
            place,
            format!("sftp://backup@{}{dir}/{name}.dump", srv.addr)
        );
        assert!(restore.contains("scp -P "), "{restore}");
        assert_eq!(files(remote.path()), [format!("{name}.dump")]);
        let got = std::fs::read_to_string(remote.path().join(format!("{name}.dump"))).unwrap();
        let args = "PGDMP --format=custom --no-owner --dbname=postgres://u@h/app\n";
        assert!(got.contains(args), "{got}");
        assert!(got.contains("pw=secret"), "PGPASSWORD not passed: {got}");
    }
}

/// More than SFTP's packet and SSH's window: every byte, in order.
#[tokio::test]
async fn a_large_dump_arrives_whole() {
    let srv = start(false, openssh(&ed25519())).await;
    let (remote, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let data: Vec<u8> = (0..20u32 << 20).map(|i| (i % 251) as u8).collect();
    let src = bins.path().join("data");
    std::fs::write(&src, &data).unwrap();
    let mut b = new(srv.settings(remote.path())).unwrap();
    b.pg_dump = pg_dump(bins.path(), &format!("cat '{}'", src.display()));
    b.save("postgres://u@h/app", "app", "big").await.unwrap();
    let got = std::fs::read(remote.path().join("big.dump")).unwrap();
    assert!(got == data, "{} of {} bytes", got.len(), data.len());
}

/// The host drops the connection in the middle of the dump: a prompt error that says so, also
/// when pg_dump started a program of its own, and nothing under the final name.
#[tokio::test]
async fn a_dropped_connection_is_named() {
    let mut srv = start(false, openssh(&ed25519())).await;
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = std::mem::replace(&mut srv.addr, relay.local_addr().unwrap().to_string());
    tokio::spawn(async move {
        let (client, _) = relay.accept().await.unwrap();
        let (mut from, mut to) = client.into_split();
        let sock = tokio::net::TcpStream::connect(host).await.unwrap();
        let (mut answers, mut up) = sock.into_split();
        let back = tokio::spawn(async move { tokio::io::copy(&mut answers, &mut to).await });
        let mut first = tokio::io::AsyncReadExt::take(&mut from, 4 << 20);
        let _ = tokio::io::copy(&mut first, &mut up).await;
        back.abort();
    });
    let (remote, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut b = new(srv.settings(remote.path())).unwrap();
    b.pg_dump = pg_dump(bins.path(), "head -c 20971520 /dev/zero; true");
    let save = b.save("postgres://u@h/app", "app", "x");
    let done = tokio::time::timeout(Duration::from_secs(20), save).await;
    let e = done.expect("the backup hangs").unwrap_err();
    let want = "upload: the connection to the host was lost";
    assert!(format!("{e:#}").contains(want), "{e:#}");
    assert!(!files(remote.path()).contains(&"x.dump".to_string()));
}

/// The limit on one SFTP request is the one set here, not the library's 10 s.
#[tokio::test]
async fn a_slow_host_has_time_to_write() {
    let srv = start_slow(false, openssh(&ed25519()), Duration::from_millis(1500)).await;
    let (remote, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut b = new(srv.settings(remote.path())).unwrap();
    assert_eq!(b.request_secs, 3600);
    b.pg_dump = pg_dump(bins.path(), DUMP);
    b.save("postgres://u@h/app", "app", "slow").await.unwrap();
    assert_eq!(files(remote.path()), ["slow.dump"]);
    b.request_secs = 1;
    let e = b.save("postgres://u@h/app", "app", "x").await.unwrap_err();
    assert!(format!("{e:#}").contains("sftp backup: "), "{e:#}");
}

#[tokio::test]
async fn a_failed_backup_leaves_nothing_on_the_host() {
    let good = start(false, openssh(&ed25519())).await;
    let read_only = start(true, openssh(&ed25519())).await;
    let fail = "echo 'connection refused' >&2; exit 1";
    let midway = "head -c 4194304 /dev/zero; echo 'connection lost' >&2; exit 1";
    let wrong_host = good.lists(&ed25519().public_key().to_openssh().unwrap());
    type Edit = Box<dyn Fn(&mut SftpSettings)>;
    let keep = || -> Edit { Box::new(|_| {}) };
    let cases: Vec<(&str, &TestServer, &str, Edit, &str)> = vec![
        ("dump", &good, fail, keep(), "connection refused"),
        ("dump midway", &good, midway, keep(), "connection lost"),
        ("write", &read_only, DUMP, keep(), "sftp backup: create"),
        (
            "host key",
            &good,
            DUMP,
            Box::new(move |s| s.known_hosts = wrong_host.clone()),
            "not in known_hosts",
        ),
        (
            "client key",
            &good,
            DUMP,
            Box::new(|s| s.private_key = openssh(&ed25519())),
            "unable to authenticate",
        ),
        (
            "unreachable",
            &good,
            DUMP,
            Box::new(|s| s.port = 1),
            "connect to",
        ),
    ];
    for (name, srv, script, edit, want) in cases {
        let (remote, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut s = srv.settings(remote.path());
        edit(&mut s);
        let mut b = new(s).unwrap();
        b.pg_dump = pg_dump(bins.path(), script);
        let e = b.save("postgres://u@h/app", "app", "x").await.unwrap_err();
        assert!(format!("{e:#}").contains(want), "{name}: {e:#}");
        assert!(files(remote.path()).is_empty(), "{name}: left on the host");
    }
}

#[test]
fn settings_are_checked() {
    let e = new(SftpSettings::default()).err().unwrap().to_string();
    assert!(e.contains("REQUARA_BACKUP_SFTP_HOST"), "{e}");
    assert!(e.contains("OpenBao"), "{e}");
    let good = SftpSettings {
        host: "h".into(),
        user: "u".into(),
        private_key: openssh(&ed25519()),
        known_hosts: format!("h {}", ed25519().public_key().to_openssh().unwrap()),
        ..Default::default()
    };
    let b = new(good.clone()).unwrap();
    assert_eq!(b.settings.port, 22);
    assert_eq!(b.host_key_algos, [Algorithm::Ed25519]);
    // The error says which line, never what is in it: key material may have been put there.
    for (known_hosts, want) in [
        ("# a comment\nmisplaced-secret", "line 2 is not"),
        ("h ssh-ed25519 misplaced-secret", "line 1: "),
        ("# only a comment", "has no host key"),
    ] {
        let bad = SftpSettings {
            known_hosts: known_hosts.into(),
            ..good.clone()
        };
        let e = new(bad).err().unwrap().to_string();
        assert!(e.contains(want), "{e}");
        assert!(!e.contains("misplaced-secret"), "{e}");
    }
    for private_key in [
        "nope".to_string(),
        keygen(&["-t", "ed25519", "-N", "secret"]),
    ] {
        let bad = SftpSettings {
            private_key,
            ..good.clone()
        };
        let e = new(bad).err().unwrap().to_string();
        assert!(e.contains("passphrase is not supported"), "{e}");
    }
    assert!(!format!("{good:?}").contains("PRIVATE KEY"));
}

#[test]
fn settings_come_from_the_environment() {
    let with_port = |port: &'static str| {
        settings_from_env(move |k| {
            let v = match k {
                "REQUARA_BACKUP_SFTP_HOST" => " backup.example.com ",
                "REQUARA_BACKUP_SFTP_PORT" => port,
                "REQUARA_BACKUP_SFTP_USER" => "requara",
                "REQUARA_BACKUP_SFTP_DIR" => "/srv/backups",
                _ => return None,
            };
            Some(v.to_string())
        })
    };
    let want = SftpSettings {
        host: "backup.example.com".into(),
        port: 2222,
        user: "requara".into(),
        dir: "/srv/backups".into(),
        ..Default::default()
    };
    assert_eq!(with_port("2222").unwrap(), want);
    for p in ["ssh", "0", "70000"] {
        assert!(with_port(p).is_err(), "port {p}");
    }
}

#[test]
fn addresses_are_normalized_as_go_does() {
    for (a, want) in [
        ("h:22", "h"),
        ("h", "h"),
        ("h:2222", "[h]:2222"),
        ("[h]:2222", "[h]:2222"),
        ("[::1]:22", "::1"),
    ] {
        assert_eq!(normalize(a), want, "{a}");
    }
    assert_eq!(addr("::1", 22), "[::1]:22");
}

/// Every kind of known_hosts line, against a real connection. Go has the same cases
/// (TestSFTPBackupKnownHostsLines).
#[tokio::test]
async fn known_hosts_lines() {
    let srv = start(false, openssh(&ed25519())).await;
    let bins = tempfile::tempdir().unwrap();
    let (at, host) = (&srv.addr, normalize(&srv.addr));
    let (key, other) = (&srv.host_key, ed25519().public_key().to_openssh().unwrap());
    let plain = format!("{host} {key}");
    let (revoked, ca, none) = (
        "marked @revoked",
        "host certificates are not supported",
        "has no host key",
    );
    for (name, text, want) in [
        ("ssh-keyscan", format!("# {at} SSH-2.0-Go\n{plain}"), ""),
        (
            "several hosts",
            format!("example.com,{plain} a comment"),
            "",
        ),
        (
            "old key revoked, new trusted",
            format!("@revoked {host} {other}\n{plain}"),
            "",
        ),
        (
            "revoked for another host",
            format!("@revoked example.com {key}\n{plain}"),
            "",
        ),
        (
            "revoked with an exception",
            format!("@revoked *,!{host} {key}\n{plain}"),
            "",
        ),
        ("revoked", format!("@revoked {plain}"), none),
        (
            "revoked and trusted",
            format!("{plain}\n@revoked {plain}"),
            revoked,
        ),
        (
            "revoked, another one trusted",
            format!("@revoked {plain}\n{plain}\n{host} {other}"),
            revoked,
        ),
        (
            "revoked for every host",
            format!("@revoked * {key}\n{plain}"),
            revoked,
        ),
        (
            "revoked by pattern",
            format!("@revoked [127.0.0.?]:* {key}\n{plain}"),
            revoked,
        ),
        (
            "revoked without a port",
            format!("@revoked 127.0.0.1 {key}\n{plain}"),
            revoked,
        ),
        (
            "revoked by pattern, no port",
            format!("@revoked 127.0.0.* {key}\n{plain}"),
            revoked,
        ),
        (
            "exception without a port",
            format!("@revoked *,!127.0.0.1 {key}\n{plain}"),
            revoked,
        ),
        (
            "authority without a port",
            format!("@cert-authority 127.0.0.1 {other}\n{plain}"),
            "",
        ),
        (
            "revoked under a hashed name",
            format!("@revoked |1|c2FsdA==|aGFzaA== {key}\n{plain}"),
            revoked,
        ),
        (
            "authority for this host",
            format!("{plain}\n@cert-authority {host} {other}"),
            ca,
        ),
        (
            "authority for every host",
            format!("{plain}\n@cert-authority * {other}"),
            ca,
        ),
        (
            "authority for another host",
            format!("@cert-authority *.example.com {other}\n{plain}"),
            "",
        ),
        (
            "only an authority elsewhere",
            format!("@cert-authority *.example.com {other}"),
            none,
        ),
        (
            "unknown marker",
            format!("@other {plain}\n{plain}"),
            "not supported",
        ),
    ] {
        let remote = tempfile::tempdir().unwrap();
        let mut s = srv.settings(remote.path());
        s.known_hosts = text;
        let got = match new(s) {
            Ok(mut b) => {
                b.pg_dump = pg_dump(bins.path(), DUMP);
                b.save("postgres://u@h/app", "app", "x").await.map(|_| ())
            }
            Err(e) => Err(e),
        };
        match got {
            Ok(()) => assert_eq!(want, "", "{name}: a backup was made"),
            Err(e) => assert!(
                !want.is_empty() && format!("{e:#}").contains(want),
                "{name}: {e:#}"
            ),
        }
    }
}
