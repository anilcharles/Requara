//! Settings, read the way the Go server reads them (internal/config): plain
//! settings from environment variables, secrets from OpenBao.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};

use crate::bao;

/// The settings from the environment, and the secrets from OpenBao. routes::build_state turns
/// the secrets into the sign-in providers, the admin list and the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub env: String,
    pub addr: String,
    pub frontend_url: String,
    pub public_url: String,
    pub org_name: String,
    pub static_dir: Option<String>,
    pub allow_private_network: bool,
    pub allowed_domains: Vec<String>,
    pub demo_invites: Vec<String>,
    pub audit_retention_days: i64,
    pub backup_method: String,
    pub backup_dir: String,
    pub backup_keep: usize,
    /// Where the s3 backup method uploads to; the keys from OpenBao.
    pub backup_s3: crate::backup_s3::S3Settings,
    /// Where the sftp backup method copies to; the key and known_hosts from OpenBao.
    pub backup_sftp: crate::backup_sftp::SftpSettings,
    pub database_url: String,
    pub secrets: Secrets,
}

/// What the server reads from OpenBao at start (secret/requara/<env>/*), as Go's config.Load reads
/// it. All of it is read before the database is touched, so a refused start leaves it as it was.
#[derive(Clone, Default, PartialEq)]
pub struct Secrets {
    pub postgres: Secret,
    pub s3: Secret,
    pub smtp: Secret,
    pub session: Secret,
    /// "<id>_client_secret" per sign-in provider. Optional.
    pub auth: Secret,
    /// The older single-provider settings, read only without REQUARA_AUTH_PROVIDERS. Optional.
    pub oidc: Secret,
    /// The instance admins, key "emails". Optional.
    pub admins: Secret,
    /// The s3 and sftp backup methods' keys; read only for those methods.
    pub backup: Secret,
}

pub type Secret = HashMap<String, String>;

/// Never prints a value.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets(..)")
    }
}

impl Secrets {
    pub async fn read(client: &bao::Client, env: &str, auth_providers: &str) -> Result<Secrets> {
        let required =
            |name: &'static str| async move { client.kv(&format!("requara/{env}/{name}")).await };
        // Optional, but only a missing secret counts as empty. A failed read says nothing about
        // what the secret holds: an unread admin list would take everyone's admin rights away
        // (sync_admins), an unread client secret would break sign-in (issue #971).
        let optional = |name: &'static str, problem: &'static str| async move {
            let secret = client
                .kv_if_present(&format!("requara/{env}/{name}"))
                .await
                .with_context(|| {
                    format!(
                        "{problem}, so the server does not start: the OpenBao policy must allow read on \
                         secret/data/requara/{env}/{name}, even when that secret isn't used"
                    )
                })?;
            anyhow::Ok(secret.unwrap_or_default())
        };
        let mut s = Secrets {
            postgres: required("postgres").await?,
            s3: required("s3").await?,
            smtp: required("smtp").await?,
            session: required("session").await?,
            ..Default::default()
        };
        if list(auth_providers).is_empty() {
            s.oidc = optional("oidc", "can't read the sign-in provider's settings").await?;
        } else {
            s.auth = optional("auth", "can't read the sign-in providers' client secrets").await?;
        }
        s.admins = optional("admins", "can't tell who the instance admins are").await?;
        Ok(s)
    }
}

/// Reads the environment and OpenBao (AppRole, then secret/requara/<env>/*).
pub async fn load() -> Result<Config> {
    let mut cfg = from_env(|k| std::env::var(k).ok())?;
    let (role_id, secret_id) = bao::credentials()?;
    let client = bao::Client::login(&bao_addr(), &role_id, &secret_id).await?;
    let providers = std::env::var("REQUARA_AUTH_PROVIDERS").unwrap_or_default();
    cfg.secrets = Secrets::read(&client, &cfg.env, &providers).await?;
    if cfg.backup_method == "s3" {
        cfg.secrets.backup = client
            .kv(&format!("requara/{}/backup", cfg.env))
            .await
            .with_context(|| {
                format!(
                    "the s3 backup method reads its keys from OpenBao secret/requara/{}/backup",
                    cfg.env
                )
            })?;
        let keys = &cfg.secrets.backup;
        cfg.backup_s3.access_key = keys.get("access_key").cloned().unwrap_or_default();
        cfg.backup_s3.secret_key = keys.get("secret_key").cloned().unwrap_or_default();
    }
    if cfg.backup_method == "sftp" {
        cfg.secrets.backup = client
            .kv(&format!("requara/{}/backup", cfg.env))
            .await
            .with_context(|| {
                format!(
                    "the sftp backup method reads its key from OpenBao secret/requara/{}/backup",
                    cfg.env
                )
            })?;
        let keys = &cfg.secrets.backup;
        cfg.backup_sftp.private_key = keys.get("private_key").cloned().unwrap_or_default();
        cfg.backup_sftp.known_hosts = keys.get("known_hosts").cloned().unwrap_or_default();
    }
    cfg.database_url = cfg.secrets.postgres.get("url").cloned().unwrap_or_default();
    if cfg.database_url.is_empty() {
        bail!("openbao secret/requara/{}/postgres has no url", cfg.env);
    }
    check_secrets(&cfg, |k| std::env::var(k).unwrap_or_default())?;
    Ok(cfg)
}

/// What Go's config.Load refuses before the database is touched: sign-in providers that don't
/// parse, a short session key, and the email sign-in without SMTP. routes::build_state uses the
/// same settings later.
pub fn check_secrets(cfg: &Config, getenv: impl Fn(&str) -> String + Copy) -> Result<()> {
    let s = &cfg.secrets;
    let providers = crate::config_providers::parse_providers(getenv, &s.auth, &s.oidc)
        .map_err(anyhow::Error::msg)?;
    if s.session.get("hash_key").map_or(0, String::len) < 32 {
        bail!("session hash_key in OpenBao is too short");
    }
    if s.smtp.get("addr").is_none_or(String::is_empty)
        && providers.iter().any(|p| p.kind == "email")
    {
        bail!(
            "the email sign-in provider needs SMTP: set addr in OpenBao secret/requara/{}/smtp",
            cfg.env
        );
    }
    Ok(())
}

pub fn bao_addr() -> String {
    std::env::var("BAO_ADDR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:8200".into())
}

/// The settings from the environment. getenv returns None for unset variables
/// (an empty value counts as unset, as in the Go server). database_url is
/// left empty: it comes from OpenBao.
pub fn from_env(getenv: impl Fn(&str) -> Option<String>) -> Result<Config> {
    let get = |k: &str, def: &str| {
        getenv(k)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| def.to_string())
    };
    let env_name = get("REQUARA_ENV", "dev");
    let (backup_method, backup_dir) = backup_settings(&getenv, &env_name);
    let backup_keep = backup_keep(&getenv)?;
    // Go reads (and checks) these only for the sftp method.
    let backup_sftp = if backup_method == "sftp" {
        crate::backup_sftp::settings_from_env(&getenv)?
    } else {
        Default::default()
    };
    let allow_private_network = match getenv("REQUARA_ALLOW_PRIVATE_NETWORK").as_deref() {
        Some("true") => true,
        Some("") | None => env_name == "dev",
        Some(_) => false,
    };
    let allowed = get("REQUARA_ALLOWED_DOMAINS", &get("REQUARA_SSO_DOMAINS", "*"));
    let audit_retention_days =
        match getenv("REQUARA_AUDIT_RETENTION_DAYS").filter(|v| !v.is_empty()) {
            None => 365,
            Some(v) => match v.parse::<i64>() {
                Ok(n) if n >= 0 => n,
                _ => bail!("REQUARA_AUDIT_RETENTION_DAYS must be a number of days (0 = forever)"),
            },
        };
    Ok(Config {
        frontend_url: get("REQUARA_FRONTEND_URL", "http://localhost:5173")
            .trim_end_matches('/')
            .to_string(),
        public_url: get("REQUARA_PUBLIC_URL", "http://localhost:8080")
            .trim_end_matches('/')
            .to_string(),
        addr: get("REQUARA_ADDR", ":8080"),
        org_name: get("REQUARA_ORG_NAME", "Requara"),
        static_dir: getenv("REQUARA_STATIC_DIR").filter(|v| !v.is_empty()),
        allow_private_network,
        allowed_domains: list(&allowed)
            .into_iter()
            .map(|d| d.to_lowercase())
            .collect(),
        demo_invites: list(&getenv("REQUARA_DEV_DEMO_INVITES").unwrap_or_default())
            .into_iter()
            .map(|e| e.to_lowercase())
            .collect(),
        audit_retention_days,
        backup_method,
        backup_dir,
        backup_keep,
        backup_s3: crate::backup_s3::settings_from_env(&getenv),
        backup_sftp,
        database_url: String::new(),
        secrets: Secrets::default(),
        env: env_name,
    })
}

/// REQUARA_BACKUP_METHOD (file, database, s3, sftp or off) and REQUARA_BACKUP_DIR.
/// A production server dumps to /var/lib/requara/backups by default; any other
/// server takes no backup unless asked.
fn backup_settings(getenv: &impl Fn(&str) -> Option<String>, app_env: &str) -> (String, String) {
    let mut method = getenv("REQUARA_BACKUP_METHOD")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if method.is_empty() {
        method = if app_env == "prod" {
            "file".into()
        } else {
            "off".into()
        };
    }
    let dir = getenv("REQUARA_BACKUP_DIR")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/var/lib/requara/backups".into());
    (method, dir)
}

/// REQUARA_BACKUP_KEEP: file backups to keep (default 5, 0 keeps them all).
fn backup_keep(getenv: &impl Fn(&str) -> Option<String>) -> Result<usize> {
    let v = getenv("REQUARA_BACKUP_KEEP").unwrap_or_default();
    let v = v.trim();
    if v.is_empty() {
        return Ok(5);
    }
    v.parse::<usize>().with_context(|| {
        format!("REQUARA_BACKUP_KEEP {v:?}: use a whole number, 0 to keep every backup")
    })
}

/// Splits on commas and spaces, as the Go server does.
pub fn list(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| m.get(k).cloned()
    }

    #[test]
    fn defaults_match_the_go_server() {
        let cfg = from_env(env_of(&[])).unwrap();
        assert_eq!(cfg.env, "dev");
        assert_eq!(cfg.addr, ":8080");
        assert_eq!(cfg.frontend_url, "http://localhost:5173");
        assert_eq!(cfg.public_url, "http://localhost:8080");
        assert_eq!(cfg.org_name, "Requara");
        assert_eq!(cfg.backup_method, "off");
        assert_eq!(cfg.backup_dir, "/var/lib/requara/backups");
        assert_eq!(cfg.backup_keep, 5);
        assert_eq!(cfg.audit_retention_days, 365);
        assert!(cfg.allow_private_network, "dev lets Send reach localhost");
        assert_eq!(cfg.allowed_domains, vec!["*"]);
    }

    #[test]
    fn prod_defaults_to_a_file_backup_and_no_private_network() {
        let cfg = from_env(env_of(&[("REQUARA_ENV", "prod")])).unwrap();
        assert_eq!(cfg.backup_method, "file");
        assert!(!cfg.allow_private_network);
    }

    #[test]
    fn older_names_and_trimmed_urls() {
        let cfg = from_env(env_of(&[
            ("REQUARA_SSO_DOMAINS", "Acme.com, fieldline.example"),
            ("REQUARA_FRONTEND_URL", "https://req.example.com/"),
            ("REQUARA_BACKUP_METHOD", " Database "),
            ("REQUARA_BACKUP_KEEP", "0"),
            ("REQUARA_DEV_DEMO_INVITES", "Dana@Fieldline.example"),
        ]))
        .unwrap();
        assert_eq!(cfg.allowed_domains, vec!["acme.com", "fieldline.example"]);
        assert_eq!(cfg.frontend_url, "https://req.example.com");
        assert_eq!(cfg.backup_method, "database");
        assert_eq!(cfg.backup_keep, 0);
        assert_eq!(cfg.demo_invites, vec!["dana@fieldline.example"]);
    }

    #[test]
    fn bad_numbers_are_refused() {
        assert!(from_env(env_of(&[("REQUARA_BACKUP_KEEP", "-1")])).is_err());
        assert!(from_env(env_of(&[("REQUARA_BACKUP_KEEP", "many")])).is_err());
        assert!(from_env(env_of(&[("REQUARA_AUDIT_RETENTION_DAYS", "-3")])).is_err());
        assert_eq!(
            from_env(env_of(&[("REQUARA_AUDIT_RETENTION_DAYS", "0")]))
                .unwrap()
                .audit_retention_days,
            0
        );
    }

    #[test]
    fn private_network_flag() {
        let on = from_env(env_of(&[
            ("REQUARA_ALLOW_PRIVATE_NETWORK", "true"),
            ("REQUARA_ENV", "prod"),
        ]))
        .unwrap();
        assert!(on.allow_private_network);
        let other = from_env(env_of(&[("REQUARA_ALLOW_PRIVATE_NETWORK", "yes")])).unwrap();
        assert!(!other.allow_private_network);
    }

    /// The checks Go's config.Load makes before the database is touched (#988).
    #[test]
    fn secrets_are_checked_before_the_database() {
        let mut cfg = from_env(env_of(&[])).unwrap();
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default()
            }
        };
        let email: &'static [(&str, &str)] = &[("REQUARA_AUTH_PROVIDERS", "email")];
        cfg.secrets.session = HashMap::from([("hash_key".into(), "k".repeat(32))]);
        let err = check_secrets(&cfg, env(email)).unwrap_err().to_string();
        assert!(
            err.starts_with("the email sign-in provider needs SMTP"),
            "{err}"
        );
        cfg.secrets.smtp = HashMap::from([("addr".into(), "mail:25".into())]);
        check_secrets(&cfg, env(email)).unwrap();
        cfg.secrets.session = HashMap::from([("hash_key".into(), "short".into())]);
        let err = check_secrets(&cfg, env(email)).unwrap_err().to_string();
        assert_eq!(err, "session hash_key in OpenBao is too short");
    }
}
