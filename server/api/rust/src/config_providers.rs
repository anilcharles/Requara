//! Sign-in providers, read the way the Go server reads them
//! (internal/config/providers.go and product.go). Pure: the environment and the
//! OpenBao secrets are passed in, so the same fixtures check both servers
//! (rust/fixtures/auth, written by internal/config's TestExportProviderFixtures).

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use percent_encoding::percent_decode_str;
use regex::Regex;
use serde::Serialize;

/// The identity provider behind a sign-in option (Keycloak, Okta, …).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Product {
    pub id: String,
    pub name: String,
}

/// One way to sign in. Requara supports any number at once.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct AuthProvider {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,

    pub client_id: String,
    pub client_secret: String,
    pub scopes: Vec<String>,

    pub issuer: String,
    pub discovery_url: String,
    pub skip_issuer_check: bool,
    pub roles_claims: Vec<String>,
    pub groups_claims: Vec<String>,

    pub github_url: String,
    pub github_api: String,
    pub allowed_orgs: Vec<String>,

    pub account_url: String,
    pub product: Product,
    pub trust_email: bool,

    pub saml_metadata_url: String,
    pub saml_metadata_file: String,
    pub saml_sso_url: String,
    pub saml_idp_entity_id: String,
    pub saml_idp_cert: String,
    pub saml_entity_id: String,
    pub saml_sp_cert_file: String,
    pub saml_sp_key_file: String,
    pub saml_email_attrs: Vec<String>,
    pub saml_name_attrs: Vec<String>,
    pub saml_groups_attrs: Vec<String>,
}

const PROVIDER_ID_RULE: &str = "use lower-case letters, digits, - and _, starting with a letter or digit, at most 40 characters";

static PROVIDER_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,39}$").expect("static regex"));

const SAML_EMAIL_ATTRS: &str = "email,mail,emailAddress,http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress,urn:oid:0.9.2342.19200300.100.1.3";
const SAML_NAME_ATTRS: &str = "displayName,name,http://schemas.microsoft.com/identity/claims/displayname,http://schemas.xmlsoap.org/ws/2005/05/identity/claims/name,urn:oid:2.16.840.1.113730.3.1.241";
const SAML_GROUPS_ATTRS: &str = "groups,memberOf,http://schemas.microsoft.com/ws/2008/06/identity/claims/groups,http://schemas.microsoft.com/ws/2008/06/identity/claims/role";

/// The environment variable name of one provider setting: REQUARA_AUTH_<ID>_<SETTING>.
pub fn env_key(id: &str, setting: &str) -> String {
    format!(
        "REQUARA_AUTH_{}_{}",
        id.replace('-', "_").to_uppercase(),
        setting
    )
}

/// Go's strings.FieldsFunc on ',' and ' ': empty items are dropped.
pub fn list(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

/// Go's %q for the ids and types in the error messages (strconv.Quote).
fn go_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn trim_slash(s: &str) -> String {
    s.trim_end_matches('/').to_string()
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// AdminGroups and PublisherGroups, as loadProviders reads them.
pub fn group_settings(getenv: impl Fn(&str) -> String) -> (Vec<String>, Vec<String>) {
    let or = |k: &str, def: &str| {
        let v = getenv(k);
        if v.is_empty() { def.to_string() } else { v }
    };
    (
        list(&or("REQUARA_ADMIN_GROUPS", "requara-admin")),
        list(&or(
            "REQUARA_PUBLISHER_GROUPS",
            "requara-admin,api-designer",
        )),
    )
}

/// Reads REQUARA_AUTH_PROVIDERS and each provider's settings. Without it, the
/// single-provider REQUARA_OIDC_* settings still work (as id "sso").
/// `secrets` holds OpenBao's auth secrets ("<id>_client_secret"), `legacy` the
/// older oidc secret entries. Errors are the Go server's messages.
pub fn parse_providers(
    getenv: impl Fn(&str) -> String,
    secrets: &HashMap<String, String>,
    legacy: &HashMap<String, String>,
) -> Result<Vec<AuthProvider>, String> {
    let get = |k: &str, def: &str| {
        let v = getenv(k);
        if v.is_empty() { def.to_string() } else { v }
    };
    let legacy_get = |k: &str| legacy.get(k).cloned().unwrap_or_default();

    let ids = list(&getenv("REQUARA_AUTH_PROVIDERS"));
    if ids.is_empty() {
        // Single-provider settings from before REQUARA_AUTH_PROVIDERS.
        let issuer = get("REQUARA_OIDC_ISSUER", &legacy_get("issuer"));
        if issuer.is_empty() {
            return Err("no sign-in providers: set REQUARA_AUTH_PROVIDERS (e.g. google,github) and their REQUARA_AUTH_<ID>_* settings".into());
        }
        let mut secret = legacy_get("client_secret");
        if secret.is_empty() {
            secret = getenv("REQUARA_OIDC_CLIENT_SECRET");
        }
        let p = AuthProvider {
            id: "sso".into(),
            kind: "oidc".into(),
            name: get("REQUARA_OIDC_PROVIDER_NAME", "SSO"),
            issuer: trim_slash(&issuer),
            client_id: get("REQUARA_OIDC_CLIENT_ID", &legacy_get("client_id")),
            client_secret: secret,
            discovery_url: trim_slash(&getenv("REQUARA_OIDC_DISCOVERY_URL")),
            scopes: list(&get("REQUARA_OIDC_SCOPES", "openid profile email")),
            roles_claims: list(&get("REQUARA_OIDC_ROLES_CLAIM", "roles,realm_access.roles")),
            groups_claims: list(&get("REQUARA_OIDC_GROUPS_CLAIM", "groups")),
            account_url: getenv("REQUARA_OIDC_ACCOUNT_URL"),
            ..Default::default()
        };
        if p.client_id.is_empty() {
            return Err("REQUARA_OIDC_CLIENT_ID is required with REQUARA_OIDC_ISSUER".into());
        }
        return Ok(vec![p]);
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // settings prefix -> the id that uses it
    let mut env_ids: HashMap<String, String> = HashMap::new();
    for raw in ids {
        let id = raw.to_lowercase();
        if !seen.insert(id.clone()) {
            continue;
        }
        if !PROVIDER_ID.is_match(&id) {
            return Err(format!(
                "REQUARA_AUTH_PROVIDERS: {} is not a valid provider id ({PROVIDER_ID_RULE})",
                go_quote(&id)
            ));
        }
        // "my-idp" and "my_idp" would both read REQUARA_AUTH_MY_IDP_*.
        let prefix = env_key(&id, "");
        if let Some(other) = env_ids.get(&prefix) {
            return Err(format!(
                "REQUARA_AUTH_PROVIDERS: {} and {} both read their settings from {prefix}*; rename one of them",
                go_quote(other),
                go_quote(&id)
            ));
        }
        env_ids.insert(prefix, id.clone());

        let k = |setting: &str| getenv(&env_key(&id, setting));
        let or = |setting: &str, def: &str| {
            let v = k(setting);
            if v.is_empty() { def.to_string() } else { v }
        };
        let mut p = AuthProvider {
            id: id.clone(),
            kind: or("TYPE", preset_type(&id)).to_lowercase(),
            client_id: k("CLIENT_ID"),
            client_secret: secrets
                .get(&format!("{id}_client_secret"))
                .cloned()
                .unwrap_or_default(),
            discovery_url: trim_slash(&k("DISCOVERY_URL")),
            account_url: k("ACCOUNT_URL"),
            ..Default::default()
        };
        if p.client_secret.is_empty() {
            p.client_secret = k("CLIENT_SECRET");
        }
        let base = trim_slash(&k("URL")); // self-hosted GitLab / GitHub Enterprise

        if p.kind == "github" {
            p.name = or("NAME", "GitHub");
            p.github_url = or("URL", "https://github.com");
            p.github_api = if base.is_empty() {
                "https://api.github.com".into()
            } else {
                format!("{base}/api/v3")
            };
            p.github_api = trim_slash(&or("API_URL", &p.github_api));
            p.github_url = trim_slash(&p.github_url);
            p.scopes = list(&or("SCOPES", "read:user user:email read:org"));
            p.allowed_orgs = list(&k("ALLOWED_ORGS"));
        } else if p.kind == "oidc" && id == "google" {
            p.name = or("NAME", "Google");
            p.issuer = "https://accounts.google.com".into();
            p.account_url = or("ACCOUNT_URL", "https://myaccount.google.com");
        } else if p.kind == "oidc" && id == "microsoft" {
            p.name = or("NAME", "Microsoft");
            let tenant = or("TENANT", "organizations");
            p.issuer = format!("https://login.microsoftonline.com/{tenant}/v2.0");
            // Multi-tenant endpoints issue tokens naming each user's own tenant.
            p.skip_issuer_check =
                matches!(tenant.as_str(), "organizations" | "common" | "consumers");
            p.account_url = or("ACCOUNT_URL", "https://myaccount.microsoft.com");
        } else if p.kind == "oidc" && id == "gitlab" {
            p.name = or("NAME", "GitLab");
            p.issuer = or("URL", "https://gitlab.com");
        } else if p.kind == "oidc" {
            p.name = k("NAME"); // else named after the product below
            p.issuer = k("ISSUER");
        } else if p.kind == "email" {
            // Sign in with a one-time link sent by email (needs SMTP).
            p.name = or("NAME", "Email");
            p.product = Product {
                id: "email".into(),
                name: "Email".into(),
            };
            p.trust_email = true;
            out.push(p);
            continue;
        } else if p.kind == "saml" {
            p.name = k("NAME"); // named after the product below
            p.saml_metadata_url = k("METADATA_URL");
            p.saml_metadata_file = k("METADATA_FILE");
            p.saml_sso_url = k("SSO_URL");
            p.saml_idp_entity_id = k("IDP_ENTITY_ID");
            p.saml_idp_cert = or("IDP_CERT", &k("IDP_CERT_FILE"));
            p.saml_entity_id = k("ENTITY_ID");
            p.saml_sp_cert_file = k("SP_CERT_FILE");
            p.saml_sp_key_file = k("SP_KEY_FILE");
            p.saml_email_attrs = list(&or("EMAIL_ATTR", SAML_EMAIL_ATTRS));
            p.saml_name_attrs = list(&or("NAME_ATTR", SAML_NAME_ATTRS));
            p.saml_groups_attrs = list(&or("GROUPS_ATTR", SAML_GROUPS_ATTRS));
            // The company's own identity provider vouches for its people.
            p.trust_email = k("TRUST_EMAIL") != "false";
            if p.saml_metadata_url.is_empty()
                && p.saml_metadata_file.is_empty()
                && (p.saml_sso_url.is_empty() || p.saml_idp_cert.is_empty())
            {
                return Err(format!(
                    "{} (or {}, or {} and {}) is required for the SAML provider {}",
                    env_key(&id, "METADATA_URL"),
                    env_key(&id, "METADATA_FILE"),
                    env_key(&id, "SSO_URL"),
                    env_key(&id, "IDP_CERT"),
                    go_quote(&id)
                ));
            }
            if p.saml_sp_cert_file.is_empty() != p.saml_sp_key_file.is_empty() {
                return Err(format!(
                    "set both {} and {}, or neither",
                    env_key(&id, "SP_CERT_FILE"),
                    env_key(&id, "SP_KEY_FILE")
                ));
            }
            p.product = identity_product(&p);
            if p.name.is_empty() {
                p.name = if p.product.name.is_empty() {
                    "SSO (SAML)".into()
                } else {
                    format!("{} (SAML)", p.product.name)
                };
            }
            out.push(p);
            continue;
        } else {
            return Err(format!(
                "{}: unknown type {} (use oidc, github, saml or email)",
                env_key(&id, "TYPE"),
                go_quote(&p.kind)
            ));
        }

        if p.kind == "oidc" {
            let iss = k("ISSUER");
            if !iss.is_empty() {
                p.issuer = iss;
            }
            p.issuer = trim_slash(&p.issuer);
            p.scopes = list(&or("SCOPES", "openid profile email"));
            let groups = if id == "gitlab" {
                "groups,groups_direct"
            } else {
                "groups"
            };
            p.roles_claims = list(&or("ROLES_CLAIM", "roles,realm_access.roles"));
            p.groups_claims = list(&or("GROUPS_CLAIM", groups));
            if p.issuer.is_empty() {
                return Err(format!(
                    "{} is required for the {} provider",
                    env_key(&id, "ISSUER"),
                    go_quote(&id)
                ));
            }
        }
        if p.client_id.is_empty() {
            return Err(format!("{} is required", env_key(&id, "CLIENT_ID")));
        }
        p.product = identity_product(&p);
        if p.name.is_empty() {
            // No NAME: call it what it is (Keycloak, Okta, …).
            p.name = p.product.name.clone();
            if p.name.is_empty() {
                p.name = upper_first(&id);
            }
        }
        let v = k("TRUST_EMAIL");
        if !v.is_empty() {
            p.trust_email = v == "true";
        } else if p.kind == "github" {
            p.trust_email = true; // only the primary verified email is used
        } else if id == "microsoft" {
            // A single tenant's directory is the company's own; the multi-tenant
            // endpoints accept any tenant, whose admins can set any email.
            p.trust_email = !p.skip_issuer_check;
        }
        out.push(p);
    }
    Ok(out)
}

fn preset_type(id: &str) -> &'static str {
    match id {
        "github" => "github",
        "email" => "email",
        "saml" => "saml",
        _ => "oidc",
    }
}

impl AuthProvider {
    /// Whether anyone on the internet can get an account at this provider, so
    /// Requara must restrict who joins by domain, invite or org.
    pub fn public(&self) -> bool {
        match self.kind.as_str() {
            "github" => self.allowed_orgs.is_empty(),
            "oidc" => {
                self.id == "google"
                    || self.id == "gitlab"
                    || (self.id == "microsoft" && self.skip_issuer_check)
            }
            "email" => true,
            _ => false,
        }
    }
}

/// The product of a provider, as product.go's product(): by type or preset id,
/// else by its addresses.
fn identity_product(p: &AuthProvider) -> Product {
    let named = |id: &str, name: &str| Product {
        id: id.into(),
        name: name.into(),
    };
    match p.kind.as_str() {
        "github" => {
            if !p.github_url.is_empty() && p.github_url != "https://github.com" {
                return named("github", "GitHub Enterprise");
            }
            return named("github", "GitHub");
        }
        "email" => return named("email", "Email"),
        "saml" => {
            return detect_product(&[
                p.saml_metadata_url.as_str(),
                p.saml_sso_url.as_str(),
                p.saml_idp_entity_id.as_str(),
            ]);
        }
        _ => {}
    }
    match p.id.as_str() {
        "google" => named("google", "Google"),
        "microsoft" => named("microsoft", "Microsoft"),
        "gitlab" => named("gitlab", "GitLab"),
        _ => detect_product(&[p.issuer.as_str(), p.discovery_url.as_str()]),
    }
}

/// The product table, in the order the Go server checks it (first match wins).
const PRODUCTS: &[(&str, &str)] = &[
    ("keycloak", "Keycloak"),
    ("okta", "Okta"),
    ("auth0", "Auth0"),
    ("microsoft", "Microsoft Entra ID"),
    ("google", "Google"),
    ("gitlab", "GitLab"),
    ("authentik", "authentik"),
    ("zitadel", "ZITADEL"),
    ("onelogin", "OneLogin"),
    ("jumpcloud", "JumpCloud"),
    ("ping", "Ping Identity"),
    ("cognito", "Amazon Cognito"),
    ("adfs", "AD FS"),
    ("dex", "Dex"),
    ("casdoor", "Casdoor"),
    ("fusionauth", "FusionAuth"),
];

/// host and path (lower-case, path percent-decoded) of an address, as Go's
/// url.Parse gives them. An opaque address (no "//") has no path.
fn host_and_path(raw: &str) -> Option<(String, String)> {
    let u = url::Url::parse(raw).ok()?;
    let host = u
        .host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_lowercase();
    let path = if u.cannot_be_a_base() {
        String::new()
    } else {
        percent_decode_str(u.path())
            .decode_utf8_lossy()
            .to_lowercase()
    };
    Some((host, path))
}

fn product_matches(id: &str, h: &str, p: &str) -> bool {
    match id {
        "keycloak" => p.contains("/realms/"),
        "okta" => {
            h.ends_with(".okta.com")
                || h.ends_with(".oktapreview.com")
                || h.ends_with(".okta-emea.com")
        }
        "auth0" => h.ends_with(".auth0.com"),
        "microsoft" => {
            h == "login.microsoftonline.com"
                || h == "sts.windows.net"
                || h.ends_with(".ciamlogin.com")
                || h.ends_with(".b2clogin.com")
        }
        "google" => h == "accounts.google.com",
        "gitlab" => h == "gitlab.com",
        "authentik" => p.contains("/application/o/") || p.contains("/application/saml/"),
        "zitadel" => h.ends_with(".zitadel.cloud") || h.contains("zitadel"),
        "onelogin" => h.ends_with(".onelogin.com"),
        "jumpcloud" => h.ends_with(".jumpcloud.com"),
        "ping" => h.contains("pingone") || h.contains("pingidentity"),
        "cognito" => h.ends_with(".amazoncognito.com") || h.starts_with("cognito-idp."),
        "adfs" => p.starts_with("/adfs"),
        "dex" => p.starts_with("/dex"),
        "casdoor" => h.contains("casdoor"),
        "fusionauth" => h.contains("fusionauth"),
        _ => false,
    }
}

/// Recognizes the identity provider from its addresses (product.go DetectProduct).
pub fn detect_product(urls: &[&str]) -> Product {
    for raw in urls {
        if raw.is_empty() {
            continue;
        }
        let Some((h, p)) = host_and_path(raw) else {
            continue;
        };
        for (id, name) in PRODUCTS {
            if product_matches(id, &h, &p) {
                return Product {
                    id: (*id).into(),
                    name: (*name).into(),
                };
            }
        }
    }
    Product::default()
}
#[cfg(test)]
mod tests {
    //! The cases of internal/config/providers_test.go, under the same names.
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> String {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| map.get(k).cloned().unwrap_or_default()
    }

    fn none() -> HashMap<String, String> {
        HashMap::new()
    }

    #[test]
    fn presets_and_generic() {
        let secrets = HashMap::from([(
            "google_client_secret".to_string(),
            "from-openbao".to_string(),
        )]);
        let ps = parse_providers(
            env(&[
                (
                    "REQUARA_AUTH_PROVIDERS",
                    "google, github,microsoft,company-sso",
                ),
                ("REQUARA_AUTH_GOOGLE_CLIENT_ID", "g"),
                ("REQUARA_AUTH_GITHUB_CLIENT_ID", "gh"),
                ("REQUARA_AUTH_GITHUB_ALLOWED_ORGS", "acme"),
                ("REQUARA_AUTH_MICROSOFT_CLIENT_ID", "ms"),
                ("REQUARA_AUTH_COMPANY_SSO_CLIENT_ID", "c"),
                (
                    "REQUARA_AUTH_COMPANY_SSO_ISSUER",
                    "https://acme.okta.com/oauth2/default/",
                ),
                ("REQUARA_AUTH_COMPANY_SSO_NAME", "Acme SSO"),
                ("REQUARA_AUTH_COMPANY_SSO_GROUPS_CLAIM", "groups,teams"),
            ]),
            &secrets,
            &none(),
        )
        .unwrap();
        assert_eq!(ps.len(), 4);
        let (g, gh, ms, c) = (&ps[0], &ps[1], &ps[2], &ps[3]);
        assert_eq!(g.issuer, "https://accounts.google.com");
        assert_eq!(g.name, "Google");
        assert_eq!(g.client_secret, "from-openbao");
        assert!(g.public());
        assert_eq!(gh.kind, "github");
        assert_eq!(gh.github_api, "https://api.github.com");
        assert!(!gh.public());
        assert_eq!(gh.allowed_orgs, ["acme"]);
        assert_eq!(
            ms.issuer,
            "https://login.microsoftonline.com/organizations/v2.0"
        );
        assert!(ms.skip_issuer_check);
        assert_eq!(c.kind, "oidc");
        assert_eq!(c.issuer, "https://acme.okta.com/oauth2/default");
        assert_eq!(c.name, "Acme SSO");
        assert_eq!(c.groups_claims, ["groups", "teams"]);
        assert!(!c.public());
    }

    #[test]
    fn github_enterprise_and_single_tenant_microsoft() {
        let ps = parse_providers(
            env(&[
                ("REQUARA_AUTH_PROVIDERS", "github,microsoft"),
                ("REQUARA_AUTH_GITHUB_CLIENT_ID", "gh"),
                ("REQUARA_AUTH_GITHUB_URL", "https://github.acme.com/"),
                ("REQUARA_AUTH_MICROSOFT_CLIENT_ID", "ms"),
                (
                    "REQUARA_AUTH_MICROSOFT_TENANT",
                    "7f3c2e9a-0000-4000-8000-000000000000",
                ),
            ]),
            &none(),
            &none(),
        )
        .unwrap();
        assert_eq!(ps[0].github_url, "https://github.acme.com");
        assert_eq!(ps[0].github_api, "https://github.acme.com/api/v3");
        assert!(!ps[1].skip_issuer_check);
        assert!(!ps[1].public());
    }

    #[test]
    fn legacy_single_provider() {
        let legacy = HashMap::from([
            (
                "issuer".to_string(),
                "http://localhost:8081/realms/acme".to_string(),
            ),
            ("client_id".to_string(), "requara-web".to_string()),
            ("client_secret".to_string(), "s".to_string()),
        ]);
        let ps = parse_providers(
            env(&[("REQUARA_OIDC_PROVIDER_NAME", "Acme SSO")]),
            &none(),
            &legacy,
        )
        .unwrap();
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].id, "sso");
        assert_eq!(ps[0].name, "Acme SSO");
        assert_eq!(ps[0].client_secret, "s");
    }

    #[test]
    fn errors() {
        let cases: [&[(&str, &str)]; 4] = [
            &[],
            &[("REQUARA_AUTH_PROVIDERS", "google")],
            &[
                ("REQUARA_AUTH_PROVIDERS", "okta"),
                ("REQUARA_AUTH_OKTA_CLIENT_ID", "x"),
            ],
            &[
                ("REQUARA_AUTH_PROVIDERS", "x"),
                ("REQUARA_AUTH_X_TYPE", "saml"),
                ("REQUARA_AUTH_X_CLIENT_ID", "x"),
            ],
        ];
        for c in cases {
            assert!(parse_providers(env(c), &none(), &none()).is_err(), "{c:?}");
        }
    }

    #[test]
    fn product_names() {
        let ps = parse_providers(
            env(&[
                ("REQUARA_AUTH_PROVIDERS", "company,corp,okta,custom"),
                (
                    "REQUARA_AUTH_COMPANY_ISSUER",
                    "http://localhost:8081/realms/acme",
                ),
                ("REQUARA_AUTH_COMPANY_CLIENT_ID", "requara-web"),
                ("REQUARA_AUTH_CORP_TYPE", "saml"),
                (
                    "REQUARA_AUTH_CORP_METADATA_URL",
                    "http://idp:8080/realms/acme/protocol/saml/descriptor",
                ),
                (
                    "REQUARA_AUTH_OKTA_ISSUER",
                    "https://acme.okta.com/oauth2/default",
                ),
                ("REQUARA_AUTH_OKTA_CLIENT_ID", "x"),
                ("REQUARA_AUTH_OKTA_NAME", "Acme SSO"),
                ("REQUARA_AUTH_CUSTOM_ISSUER", "https://id.internal.example/"),
                ("REQUARA_AUTH_CUSTOM_CLIENT_ID", "x"),
            ]),
            &none(),
            &none(),
        )
        .unwrap();
        let want = [
            ("Keycloak", "keycloak"),
            ("Keycloak (SAML)", "keycloak"),
            ("Acme SSO", "okta"),
            ("Custom", ""),
        ];
        for (p, (name, product)) in ps.iter().zip(want) {
            assert_eq!(
                (p.name.as_str(), p.product.id.as_str()),
                (name, product),
                "{}",
                p.id
            );
        }
    }

    #[test]
    fn provider_ids() {
        // Each id is a SAML provider, which needs nothing but its metadata URL.
        let parse = |ids: &str| {
            let mut pairs = vec![("REQUARA_AUTH_PROVIDERS".to_string(), ids.to_string())];
            for id in list(ids) {
                let id = id.to_lowercase();
                pairs.push((env_key(&id, "TYPE"), "saml".into()));
                pairs.push((
                    env_key(&id, "METADATA_URL"),
                    "https://idp.example.com/metadata".into(),
                ));
            }
            let map: HashMap<String, String> = pairs.into_iter().collect();
            parse_providers(
                move |k: &str| map.get(k).cloned().unwrap_or_default(),
                &none(),
                &none(),
            )
        };
        for (input, want) in [
            ("google", "google"),
            ("github", "github"),
            ("microsoft", "microsoft"),
            ("gitlab", "gitlab"),
            ("keycloak", "keycloak"),
            ("email", "email"),
            ("sso", "sso"),
            ("corp", "corp"),
            ("company-sso", "company-sso"),
            ("my_idp", "my_idp"),
            ("okta2", "okta2"),
            ("2fa", "2fa"),
            ("a", "a"),
            ("Okta", "okta"),
            ("COMPANY-SSO", "company-sso"),
        ] {
            let ps = parse(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(ps.len(), 1, "{input}");
            assert_eq!(ps[0].id, want);
        }
        for bad in [
            "my&idp", "a/b", "x?y", "a%20b", "a#b", "a.b", "a:b", "a=b", "a+b", "a\\b", "a\"b",
            "a'b", "a$b", "a\tb", "a\nb", "-corp", "_corp", "idé", "окта",
        ] {
            let err = parse(&format!("google,{bad}")).expect_err(bad);
            assert!(err.contains(&go_quote(bad)), "{bad}: {err}");
            assert!(
                err.contains("lower-case letters, digits, - and _"),
                "{bad}: {err}"
            );
        }
        let long = "a".repeat(41);
        assert!(parse(&format!("google,{long}")).is_err());
        assert!(parse(&"a".repeat(40)).is_ok());
        let err = parse("my-idp,google,my_idp").expect_err("prefix clash");
        assert!(
            err.contains("\"my-idp\"")
                && err.contains("\"my_idp\"")
                && err.contains("REQUARA_AUTH_MY_IDP_"),
            "{err}"
        );
        let twice = parse("corp,CORP").expect("the same id twice is one provider");
        assert_eq!(twice.len(), 1);
    }

    #[test]
    fn group_settings_default() {
        let (admins, publishers) = group_settings(env(&[]));
        assert_eq!(admins, ["requara-admin"]);
        assert_eq!(publishers, ["requara-admin", "api-designer"]);
    }
}
