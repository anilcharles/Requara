//! The sftp backup method (internal/db/backup_sftp.go): a pg_dump custom-format archive
//! streamed to a remote host over SFTP (SSH). It writes <name>.dump.partial and renames it once
//! the dump is complete, so a failed backup never looks like a finished one. The host key must
//! be in known_hosts (checking can't be turned off); the private key has no passphrase.

use std::{process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use futures::future::BoxFuture;
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::backup::{Saver, strip_password};

/// Where the sftp backup goes. The private key and the known_hosts entry come from OpenBao
/// (secret/requara/<env>/backup); the rest from REQUARA_BACKUP_SFTP_*.
#[derive(Clone, Default, PartialEq)]
pub struct SftpSettings {
    pub host: String,
    /// 22 when 0.
    pub port: u16,
    pub user: String,
    /// The remote directory; it must exist. Empty is the login directory.
    pub dir: String,
    /// An OpenSSH or PEM private key without a passphrase.
    pub private_key: String,
    /// The server's host key in known_hosts format.
    pub known_hosts: String,
}

/// Never prints the key.
impl std::fmt::Debug for SftpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// Go's backupSFTPSettings: REQUARA_BACKUP_SFTP_HOST, _PORT, _USER and _DIR. The key and
/// known_hosts are filled in from OpenBao by config::load.
pub fn settings_from_env(getenv: impl Fn(&str) -> Option<String>) -> Result<SftpSettings> {
    let get = |k: &str| getenv(k).unwrap_or_default().trim().to_string();
    let mut s = SftpSettings {
        host: get("REQUARA_BACKUP_SFTP_HOST"),
        user: get("REQUARA_BACKUP_SFTP_USER"),
        dir: get("REQUARA_BACKUP_SFTP_DIR"),
        ..Default::default()
    };
    let p = get("REQUARA_BACKUP_SFTP_PORT");
    if !p.is_empty() {
        s.port = p
            .parse::<u16>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| anyhow!("REQUARA_BACKUP_SFTP_PORT {p:?} is not a port number"))?;
    }
    Ok(s)
}

/// How long the host may take to answer one SFTP request. The library's own limit is 10 s, too
/// short for a slow disk writing out a large dump (fsync); Go has no limit. A host that is gone
/// is noticed by the SSH keepalive instead.
const REQUEST_SECS: u64 = 60 * 60;

pub struct SftpBackup {
    pub settings: SftpSettings,
    /// The pg_dump binary.
    pub pg_dump: String,
    /// How long the host may take to answer one SFTP request (REQUEST_SECS).
    request_secs: u64,
    key: Arc<PrivateKey>,
    known: Arc<Vec<Known>>,
    /// The algorithms of the host's keys in known_hosts, so the server offers one of those and
    /// not another key type it also has.
    host_key_algos: Vec<Algorithm>,
}

/// One known_hosts entry.
struct Known {
    hosts: Vec<String>,
    key: PublicKey,
}

/// Go's newSFTPBackup: refuses missing settings, a key it can't read and a known_hosts without
/// a host key.
pub fn new(mut s: SftpSettings) -> Result<SftpBackup> {
    let mut missing = Vec::new();
    if s.host.is_empty() {
        missing.push("REQUARA_BACKUP_SFTP_HOST");
    }
    if s.user.is_empty() {
        missing.push("REQUARA_BACKUP_SFTP_USER");
    }
    if s.private_key.is_empty() || s.known_hosts.is_empty() {
        missing.push("private_key and known_hosts in OpenBao secret/requara/<env>/backup");
    }
    if !missing.is_empty() {
        bail!("the sftp backup method needs {}", missing.join(", "));
    }
    if s.port == 0 {
        s.port = 22;
    }
    let key = russh::keys::decode_secret_key(&s.private_key, None).map_err(|e| {
        anyhow!("sftp backup private_key: {e} (a key with a passphrase is not supported)")
    })?;
    let known = parse_known_hosts(&s.known_hosts)?;
    let want = normalize(&addr(&s.host, s.port));
    let mut host_key_algos = Vec::new();
    for k in known
        .iter()
        .filter(|k| k.hosts.iter().any(|h| normalize(h) == want))
    {
        host_key_algos.extend(key_algos(&k.key));
    }
    Ok(SftpBackup {
        settings: s,
        pg_dump: "pg_dump".into(),
        request_secs: REQUEST_SECS,
        key: Arc::new(key),
        known: Arc::new(known),
        host_key_algos,
    })
}

/// host:port, with brackets around an IPv6 host (Go's net.JoinHostPort).
fn addr(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Go's knownhosts.Normalize: "host" for port 22, else "[host]:port".
fn normalize(a: &str) -> String {
    let (host, port) = match a.strip_prefix('[').and_then(|r| r.split_once("]:")) {
        Some((h, p)) => (h.to_string(), p.to_string()),
        None => match a.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.to_string()),
            _ => (
                a.trim_matches(|c| c == '[' || c == ']').to_string(),
                "22".into(),
            ),
        },
    };
    if port == "22" {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// known_hosts lines (host names or [host]:port, as ssh-keyscan prints them; hashed entries are
/// not supported). An error names the line's number, never its text.
fn parse_known_hosts(text: &str) -> Result<Vec<Known>> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace().peekable();
        if fields.peek().is_some_and(|f| f.starts_with('@')) {
            fields.next();
        }
        let (Some(hosts), Some(kind), Some(data)) = (fields.next(), fields.next(), fields.next())
        else {
            bail!("sftp backup known_hosts: line {n} is not a known_hosts line");
        };
        let key = PublicKey::from_openssh(&format!("{kind} {data}"))
            .map_err(|e| anyhow!("sftp backup known_hosts: line {n}: {e}"))?;
        out.push(Known {
            hosts: hosts.split(',').map(str::to_string).collect(),
            key,
        });
    }
    if out.is_empty() {
        bail!("sftp backup known_hosts has no host key");
    }
    Ok(out)
}

/// The signature algorithms a host key can use (Go's keyAlgos).
fn key_algos(key: &PublicKey) -> Vec<Algorithm> {
    match key.algorithm() {
        Algorithm::Rsa { .. } => vec![
            Algorithm::Rsa {
                hash: Some(HashAlg::Sha512),
            },
            Algorithm::Rsa {
                hash: Some(HashAlg::Sha256),
            },
            Algorithm::Rsa { hash: None },
        ],
        other => vec![other],
    }
}

/// Accepts only a host key listed in known_hosts for the address.
struct HostCheck {
    addr: String,
    known: Arc<Vec<Known>>,
}

impl russh::client::Handler for HostCheck {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let want = normalize(&self.addr);
        Ok(self.known.iter().any(|k| {
            k.key.key_data() == key.key_data() && k.hosts.iter().any(|h| normalize(h) == want)
        }))
    }
}

impl Saver for SftpBackup {
    fn method(&self) -> &'static str {
        "sftp"
    }

    fn save<'a>(
        &'a self,
        db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>> {
        Box::pin(async move {
            let s = &self.settings;
            let a = addr(&s.host, s.port);
            let remote = if s.dir.is_empty() {
                format!("{name}.dump")
            } else {
                format!("{}/{name}.dump", s.dir.trim_end_matches('/'))
            };
            let place = if remote.starts_with('/') {
                format!("sftp://{}@{a}{remote}", s.user)
            } else {
                format!("sftp://{}@{a}/{remote}", s.user)
            };
            let fs = self.connect(&a).await?;
            let tmp = format!("{remote}.partial");
            let mut file = fs
                .open_with_flags(
                    tmp.as_str(),
                    OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
                )
                .await
                .map_err(|e| anyhow!("sftp backup: create {tmp} on {a}: {e}"))?;
            if let Err(e) = self.dump(db_url, source, &mut file).await {
                drop(file);
                let _ = fs.remove_file(tmp.as_str()).await;
                return Err(e);
            }
            if let Err(e) = file.shutdown().await {
                let _ = fs.remove_file(tmp.as_str()).await;
                bail!("sftp backup: write {place}: {e}");
            }
            let renamed = matches!(
                fs.posix_rename(tmp.as_str(), remote.as_str()).await,
                Ok(true)
            );
            if !renamed && let Err(e) = fs.rename(tmp.as_str(), remote.as_str()).await {
                let _ = fs.remove_file(tmp.as_str()).await;
                bail!("sftp backup: rename {tmp} to {remote}: {e}");
            }
            let _ = fs.close().await;
            let port = if s.port == 22 {
                String::new()
            } else {
                format!("-P {} ", s.port)
            };
            let restore = format!(
                "stop the server, download it (e.g. scp {port}{}@{}:{remote} backup.dump), \
                 then restore with: pg_restore --clean --if-exists --no-owner -d <database url> backup.dump; \
                 then start the previous image (e.g. :latest)",
                s.user, s.host
            );
            Ok((place, restore))
        })
    }
}

impl SftpBackup {
    /// SSH with the key, the host key checked against known_hosts, then the sftp subsystem.
    async fn connect(&self, a: &str) -> Result<SftpSession> {
        let s = &self.settings;
        let tcp = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::net::TcpStream::connect((s.host.as_str(), s.port)),
        )
        .await
        .map_err(|_| anyhow!("sftp backup: connect to {a}: timed out"))?
        .map_err(|e| anyhow!("sftp backup: connect to {a}: {e}"))?;
        let mut config = russh::client::Config {
            // pg_dump can be quiet for long (a table lock): no inactivity limit, but a host that
            // answers none of three keepalives is gone.
            inactivity_timeout: None,
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            ..Default::default()
        };
        if !self.host_key_algos.is_empty() {
            config.preferred.key = self.host_key_algos.clone().into();
        }
        let check = HostCheck {
            addr: a.to_string(),
            known: self.known.clone(),
        };
        let mut session = tokio::time::timeout(
            Duration::from_secs(30),
            russh::client::connect_stream(Arc::new(config), tcp, check),
        )
        .await
        .map_err(|_| anyhow!("sftp backup: ssh to {a}: timed out"))?
        .map_err(|e| match e {
            russh::Error::UnknownKey => {
                anyhow!("sftp backup: ssh to {a}: host key of {a} is not in known_hosts")
            }
            e => anyhow!("sftp backup: ssh to {a}: {e}"),
        })?;
        let hash = match self.key.algorithm() {
            Algorithm::Rsa { .. } => session
                .best_supported_rsa_hash()
                .await
                .map_err(|e| anyhow!("sftp backup: ssh to {a}: {e}"))?
                .flatten(),
            _ => None,
        };
        let auth = session
            .authenticate_publickey(
                s.user.as_str(),
                PrivateKeyWithHashAlg::new(self.key.clone(), hash),
            )
            .await
            .map_err(|e| anyhow!("sftp backup: ssh to {a}: {e}"))?;
        if !auth.success() {
            bail!("sftp backup: ssh to {a}: unable to authenticate with the private_key");
        }
        let start = async {
            let channel = session.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            let config = russh_sftp::client::Config {
                request_timeout_secs: self.request_secs,
                ..Default::default()
            };
            SftpSession::new_with_config(channel.into_stream(), config)
                .await
                .map_err(|e| anyhow!("{e}"))
        };
        start
            .await
            .map_err(|e: anyhow::Error| anyhow!("sftp backup: start sftp on {a}: {e}"))
    }

    /// Runs pg_dump into w.
    async fn dump(
        &self,
        db_url: &str,
        source: &str,
        w: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> Result<()> {
        let (url, password) = strip_password(db_url)?;
        let mut cmd = tokio::process::Command::new(&self.pg_dump);
        cmd.args(["--format=custom", "--no-owner"])
            .arg(format!("--dbname={url}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(p) = password {
            cmd.env("PGPASSWORD", p); // the password stays out of the command line
        }
        let mut child = cmd.spawn().with_context(|| format!("pg_dump {source}"))?;
        let mut out = child.stdout.take().expect("piped stdout");
        let mut err = child.stderr.take().expect("piped stderr");
        let stderr = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf).await;
            buf
        });
        let copied = tokio::io::copy(&mut out, w).await;
        if copied.is_err() {
            let _ = child.start_kill(); // the upload failed: stop pg_dump
        }
        let status = child.wait().await;
        let text = stderr.await.unwrap_or_default();
        match (copied, status) {
            (Err(e), _) => bail!("sftp backup: upload: {e}"),
            (Ok(_), Err(e)) => bail!("pg_dump {source}: {e}"),
            (Ok(_), Ok(st)) if !st.success() => bail!(
                "pg_dump {source}: {st}: {}",
                String::from_utf8_lossy(&text).trim()
            ),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "backup_sftp_tests.rs"]
mod tests;
