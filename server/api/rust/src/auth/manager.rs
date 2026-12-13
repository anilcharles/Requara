//! The configured sign-in providers (auth.go's Manager): the list the sign-in
//! screens show, a provider's settings, and the provider's logout address.
//! The sign-in flows themselves (login, callback, SAML, email links) are not
//! here yet.

use std::collections::HashMap;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::config_providers::AuthProvider;

use super::claims::Claims;
use super::github::GitHubProvider;
use super::oidc::OidcProvider;
use super::saml::SamlProvider;
use super::{LoginState, query};

/// The login-state cookie (Go's stateCookie).
pub const STATE_COOKIE: &str = "requara_login";

/// The sign-in state kept in the signed cookie, or server-side for SAML and
/// email (Go's loginState; the JSON keys are Go's, so either server reads it).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignInState {
    #[serde(rename = "p", default)]
    pub provider: String,
    #[serde(rename = "s", default)]
    pub state: String,
    #[serde(rename = "n", default)]
    pub nonce: String,
    #[serde(rename = "v", default)]
    pub verifier: String,
    #[serde(rename = "r", default)]
    pub redirect: String,
    #[serde(rename = "e", default)]
    pub exp: i64,
    #[serde(rename = "dp", default, skip_serializing_if = "is_zero")]
    pub desktop_port: i64,
    #[serde(rename = "dc", default, skip_serializing_if = "String::is_empty")]
    pub desktop_challenge: String,
    #[serde(rename = "sr", default, skip_serializing_if = "String::is_empty")]
    pub saml_request_id: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A finished sign-in (Go's Result).
#[derive(Debug)]
pub struct SignInResult {
    pub provider: String,
    pub claims: Claims,
    pub id_token: String,
    /// In-app path to return to (browser).
    pub redirect: String,
    pub desktop_port: i64,
    pub desktop_challenge: String,
}

/// Where Begin sends the browser, and the state cookie to set (none for the
/// providers whose state is kept server-side).
pub struct Begun {
    pub to: String,
    pub cookie: Option<String>,
    /// For SAML and email: the server-side state to store under flow_id.
    pub stored: Option<(String, Vec<u8>, i64)>,
}

/// What sign-in screens show (Go's ProviderInfo; the field order is Go's).
#[derive(Debug, Serialize, PartialEq)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// The identity provider behind the button (keycloak, okta, ...; "" unknown).
    pub product: String,
    #[serde(rename = "productName")]
    pub product_name: String,
}

pub struct Manager {
    order: Vec<String>,
    cfgs: HashMap<String, AuthProvider>,
    oidc: HashMap<String, Arc<OidcProvider>>,
    github: HashMap<String, GitHubProvider>,
    saml: HashMap<String, Arc<SamlProvider>>,
    key: Vec<u8>,
    frontend: String,
}

/// The URL-safe base64 of n random bytes (Go's random).
fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// Only paths inside the app (Go's safeRedirect).
pub fn safe_redirect(r: &str) -> String {
    if !r.starts_with('/') || r.starts_with("//") || r.starts_with("/\\") {
        "/".into()
    } else {
        r.to_string()
    }
}

fn challenge_ok(c: &str) -> bool {
    c.len() == 43
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The first value of a query parameter (Go's url.Values.Get).
pub fn first<'a>(q: &'a [(String, String)], k: &str) -> &'a str {
    q.iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

impl Manager {
    /// Holds every configured provider, in the configured order.
    pub fn new(
        providers: Vec<AuthProvider>,
        frontend_url: &str,
        key: Vec<u8>,
        http: reqwest::Client,
    ) -> Self {
        let redirect = format!("{frontend_url}/auth/callback");
        let mut m = Manager {
            order: Vec::new(),
            cfgs: HashMap::new(),
            oidc: HashMap::new(),
            github: HashMap::new(),
            saml: HashMap::new(),
            key,
            frontend: frontend_url.to_string(),
        };
        for c in providers {
            if c.kind == "github" {
                m.github.insert(
                    c.id.clone(),
                    GitHubProvider::new(c.clone(), &redirect, http.clone()),
                );
            }
            if c.kind == "oidc" {
                m.oidc.insert(
                    c.id.clone(),
                    Arc::new(OidcProvider::new(c.clone(), &redirect, http.clone())),
                );
            }
            if c.kind == "saml" {
                m.saml.insert(
                    c.id.clone(),
                    Arc::new(SamlProvider::new(c.clone(), frontend_url)),
                );
            }
            m.order.push(c.id.clone());
            m.cfgs.insert(c.id.clone(), c);
        }
        m
    }

    /// Looks every OpenID Connect issuer up in the background, as Go does at
    /// start, so the first sign-in is fast and a logout address is known.
    pub fn warm_up(&self) {
        for (id, p) in &self.oidc {
            let (id, p) = (id.clone(), p.clone());
            tokio::spawn(async move {
                if let Err(e) = p.warm().await {
                    tracing::error!(provider = %id, error = %e, "sign-in provider unreachable");
                }
            });
        }
    }

    /// Loads every SAML identity provider's metadata in the background at start, as Go does, so
    /// a wrong metadata address shows in the log and not at the first sign-in.
    pub fn warm_up_saml(&self) {
        for (id, sp) in &self.saml {
            let (sp, id) = (sp.clone(), id.clone());
            tokio::spawn(async move {
                match sp.warm().await {
                    Err(e) => {
                        tracing::error!(provider = %id, error = %e, "SAML provider unreachable")
                    }
                    Ok(()) => tracing::info!(
                        provider = %id,
                        acs = %sp.acs_url(),
                        entity_id = %sp.entity_id(),
                        "SAML provider ready"
                    ),
                }
            });
        }
    }

    /// The sign-in options in display order.
    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.order
            .iter()
            .filter_map(|id| self.cfgs.get(id))
            .map(|c| ProviderInfo {
                id: c.id.clone(),
                name: c.name.clone(),
                kind: c.kind.clone(),
                product: c.product.id.clone(),
                product_name: c.product.name.clone(),
            })
            .collect()
    }

    /// A provider's settings, for its name and account link.
    pub fn info(&self, id: &str) -> Option<&AuthProvider> {
        self.cfgs.get(id)
    }

    /// Ends the provider's session too (when it supports RP-initiated logout)
    /// and returns to return_to.
    pub fn logout_url(&self, provider_id: &str, id_token: &str, return_to: &str) -> String {
        match self.oidc.get(provider_id) {
            Some(p) => p.logout_url(id_token, return_to),
            None => return_to.to_string(),
        }
    }

    fn sign(&self, b: &[u8]) -> String {
        let mut h = Hmac::<Sha256>::new_from_slice(&self.key).expect("hmac takes any key");
        h.update(b);
        format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(b),
            URL_SAFE_NO_PAD.encode(h.finalize().into_bytes())
        )
    }

    fn unsign(&self, s: &str) -> Result<Vec<u8>, String> {
        let (data, sig) = s.split_once('.').ok_or("bad state")?;
        let raw = URL_SAFE_NO_PAD.decode(data).map_err(|e| e.to_string())?;
        let want = URL_SAFE_NO_PAD.decode(sig).unwrap_or_default();
        let mut h = Hmac::<Sha256>::new_from_slice(&self.key).expect("hmac takes any key");
        h.update(&raw);
        h.verify_slice(&want).map_err(|_| "bad state signature")?;
        Ok(raw)
    }

    /// Where to send the browser for ?provider= (optional when only one is
    /// configured), as Go's Begin.
    pub async fn begin(
        &self,
        q: &[(String, String)],
        secure: bool,
        now: i64,
    ) -> Result<Begun, String> {
        let mut id = first(q, "provider").to_string();
        if id.is_empty() && self.order.len() == 1 {
            id = self.order[0].clone();
        }
        let cfg = self.cfgs.get(&id).ok_or("choose how to sign in")?;
        let mut st = SignInState {
            provider: id.clone(),
            state: random(24),
            nonce: random(24),
            verifier: random(32),
            redirect: safe_redirect(first(q, "redirect")),
            exp: now + 600,
            ..Default::default()
        };
        if let Ok(port) = first(q, "desktop_port").parse::<i64>()
            && (1024..=65535).contains(&port)
            && challenge_ok(first(q, "desktop_challenge"))
        {
            st.desktop_port = port;
            st.desktop_challenge = first(q, "desktop_challenge").to_string();
        }
        match cfg.kind.as_str() {
            "email" => {
                let flow = random(18);
                let mut to = format!("{}/signin/email?flow={flow}", self.frontend);
                let hint = first(q, "login_hint");
                if !hint.is_empty() {
                    to.push_str("&email=");
                    to.push_str(&query::query_escape(hint));
                }
                let ttl = 30 * 60;
                st.exp = now + ttl;
                let raw = serde_json::to_vec(&st).map_err(|e| e.to_string())?;
                Ok(Begun {
                    to,
                    cookie: None,
                    stored: Some((flow, raw, ttl)),
                })
            }
            "saml" => {
                // Stored server-side under a random id, which is also the RelayState: the
                // provider posts back from its own origin, without this browser's cookie.
                let flow = random(18);
                let sp = self.saml.get(&id).ok_or("choose how to sign in")?;
                let (to, request_id) = sp.auth_url(&flow).await?;
                st.saml_request_id = request_id;
                let ttl = 10 * 60;
                st.exp = now + ttl;
                let raw = serde_json::to_vec(&st).map_err(|e| e.to_string())?;
                Ok(Begun {
                    to,
                    cookie: None,
                    stored: Some((flow, raw, ttl)),
                })
            }
            _ => {
                let ls = LoginState {
                    state: st.state.clone(),
                    nonce: st.nonce.clone(),
                    verifier: st.verifier.clone(),
                };
                let hint = first(q, "login_hint");
                let to = if let Some(p) = self.oidc.get(&id) {
                    p.auth_url(&ls, hint).await?
                } else if let Some(p) = self.github.get(&id) {
                    p.auth_url(&ls, hint)
                } else {
                    return Err("choose how to sign in".into());
                };
                let raw = serde_json::to_vec(&st).map_err(|e| e.to_string())?;
                let cookie = format!(
                    "{STATE_COOKIE}={}; Path=/auth; Max-Age=600; HttpOnly;{} SameSite=Lax",
                    self.sign(&raw),
                    if secure { " Secure;" } else { "" }
                );
                Ok(Begun {
                    to,
                    cookie: Some(cookie),
                    stored: None,
                })
            }
        }
    }

    /// Handles the provider's callback (Go's Finish): the signed state cookie
    /// and the query it came back with.
    pub async fn finish(
        &self,
        cookie: Option<&str>,
        q: &[(String, String)],
        now: i64,
    ) -> Result<SignInResult, String> {
        let c = cookie.ok_or("sign-in expired, please try again")?;
        let raw = self.unsign(c)?;
        let st: SignInState = serde_json::from_slice(&raw)
            .ok()
            .filter(|s: &SignInState| now <= s.exp)
            .ok_or("sign-in expired, please try again")?;
        let cfg = self
            .cfgs
            .get(&st.provider)
            .filter(|_| {
                self.oidc.contains_key(&st.provider) || self.github.contains_key(&st.provider)
            })
            .ok_or("that sign-in option is no longer available")?;
        let e = first(q, "error");
        if !e.is_empty() {
            return Err(format!(
                "{}: {} {}",
                cfg.name,
                e,
                first(q, "error_description")
            ));
        }
        if first(q, "state") != st.state {
            return Err("state mismatch".into());
        }
        let ls = LoginState {
            state: st.state.clone(),
            nonce: st.nonce.clone(),
            verifier: st.verifier.clone(),
        };
        let code = first(q, "code");
        let (cl, id_token) = if let Some(p) = self.oidc.get(&st.provider) {
            p.exchange(code, &ls).await?
        } else if let Some(p) = self.github.get(&st.provider) {
            (p.exchange(code, &ls).await?, String::new())
        } else {
            return Err("that sign-in option is no longer available".into());
        };
        self.result(&st, cl, id_token)
    }

    fn load_state(raw: Option<Vec<u8>>, now: i64) -> Result<SignInState, String> {
        let expired = "sign-in expired, please try again";
        let raw = raw.ok_or(expired)?;
        serde_json::from_slice::<SignInState>(&raw)
            .ok()
            .filter(|s| now <= s.exp)
            .ok_or_else(|| expired.to_string())
    }

    fn is_email(&self, provider: &str) -> bool {
        self.cfgs.get(provider).is_some_and(|c| c.kind == "email")
    }

    /// The provider of a pending email sign-in and whether the desktop app
    /// started it (Go's EmailFlow); `raw` is the stored state, if any.
    pub fn email_flow(&self, raw: Option<Vec<u8>>, now: i64) -> Result<(String, bool), String> {
        let st = Self::load_state(raw, now)?;
        if !self.is_email(&st.provider) {
            return Err("state mismatch".into());
        }
        Ok((st.provider, st.desktop_port != 0))
    }

    /// Completes an email sign-in once the link was opened (Go's FinishEmail).
    pub fn finish_email(
        &self,
        raw: Option<Vec<u8>>,
        email: &str,
        now: i64,
    ) -> Result<SignInResult, String> {
        let st = Self::load_state(raw, now)?;
        if !self.is_email(&st.provider) {
            return Err("state mismatch".into());
        }
        let email = email.trim().to_lowercase();
        let local = email.split('@').next().unwrap_or("").to_string();
        let cl = Claims {
            subject: email.clone(),
            email: email.clone(),
            username: email,
            name: local,
            email_verified: true,
            ..Default::default()
        };
        self.result(&st, cl, String::new())
    }

    /// The checks Go's FinishSAML makes before it uses up the stored state: the provider
    /// exists and the response carries a RelayState.
    pub fn saml_precheck(&self, id: &str, relay_state: &str) -> Result<(), String> {
        let sp = self
            .saml
            .get(id)
            .ok_or("that sign-in option is no longer available")?;
        if relay_state.is_empty() {
            return Err(format!(
                "start signing in from Requara: sign-ins started at {} aren't accepted",
                sp.name()
            ));
        }
        Ok(())
    }

    /// Checks the identity provider's POST to /auth/saml/<id>/acs (Go's FinishSAML). `raw` is
    /// the stored state the RelayState named, already taken; `form` is the body as posted.
    pub async fn finish_saml(
        &self,
        id: &str,
        raw: Option<Vec<u8>>,
        form: &str,
        now: i64,
    ) -> Result<SignInResult, String> {
        let sp = self
            .saml
            .get(id)
            .ok_or("that sign-in option is no longer available")?;
        let st = Self::load_state(raw, now)?;
        if st.provider != id {
            return Err("state mismatch".into());
        }
        let cl = sp.finish(&st.saml_request_id, form).await?;
        self.result(&st, cl, String::new())
    }

    /// This service provider's metadata XML for the identity provider (Go's SAMLMetadata).
    pub async fn saml_metadata(&self, id: &str) -> Result<Vec<u8>, String> {
        let sp = self.saml.get(id).ok_or("no such SAML provider")?;
        sp.metadata().await
    }

    /// Finishes any provider's sign-in: namespaced subject, a name, and the
    /// email Requara needs (Go's result).
    pub fn result(
        &self,
        st: &SignInState,
        mut cl: Claims,
        id_token: String,
    ) -> Result<SignInResult, String> {
        let name = self
            .cfgs
            .get(&st.provider)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        cl.subject = format!("{}:{}", st.provider, cl.subject);
        cl.email = cl.email.trim().to_string();
        if cl.name.is_empty() {
            cl.name = format!("{} {}", cl.given_name, cl.family_name)
                .trim()
                .to_string();
        }
        if cl.name.is_empty() {
            cl.name = cl.username.clone();
        }
        if cl.email.is_empty() {
            return Err(format!(
                "{name} didn't share an email address; Requara needs one"
            ));
        }
        if cl.name.is_empty() {
            cl.name = cl.email.split('@').next().unwrap_or("").to_string();
        }
        Ok(SignInResult {
            provider: st.provider.clone(),
            claims: cl,
            id_token,
            redirect: st.redirect.clone(),
            desktop_port: st.desktop_port,
            desktop_challenge: st.desktop_challenge.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> Manager {
        Manager::new(vec![], "http://app", vec![7; 32], reqwest::Client::new())
    }

    #[test]
    fn state_is_signed_and_tampering_is_refused() {
        let m = manager();
        let s = m.sign(b"hello");
        assert_eq!(m.unsign(&s).unwrap(), b"hello");
        let (d, sig) = s.split_once('.').unwrap();
        assert!(m.unsign(&format!("{}x.{sig}", d)).is_err());
        assert!(m.unsign("nodot").is_err());
        let other = Manager::new(vec![], "http://app", vec![8; 32], reqwest::Client::new());
        assert!(other.unsign(&s).is_err());
    }

    #[test]
    fn redirects_stay_inside_the_app() {
        assert_eq!(safe_redirect("/apis/1"), "/apis/1");
        for bad in ["", "apis", "//evil.com", "/\\evil.com", "https://evil.com"] {
            assert_eq!(safe_redirect(bad), "/", "{bad}");
        }
    }

    #[test]
    fn challenge_is_43_url_safe_characters() {
        assert!(challenge_ok(&"a".repeat(43)));
        assert!(!challenge_ok(&"a".repeat(42)));
        assert!(!challenge_ok(&format!("{}+", "a".repeat(42))));
    }

    #[test]
    fn state_json_uses_gos_keys() {
        let st = SignInState {
            provider: "p".into(),
            exp: 5,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&st).unwrap(),
            r#"{"p":"p","s":"","n":"","v":"","r":"","e":5}"#
        );
    }

    #[test]
    fn result_namespaces_the_subject_and_fills_the_name() {
        let m = manager();
        let st = SignInState {
            provider: "company".into(),
            ..Default::default()
        };
        let cl = Claims {
            subject: "42".into(),
            email: " a@b.c ".into(),
            given_name: "Ada".into(),
            family_name: "L".into(),
            ..Default::default()
        };
        let r = m.result(&st, cl, String::new()).unwrap();
        assert_eq!(r.claims.subject, "company:42");
        assert_eq!(r.claims.email, "a@b.c");
        assert_eq!(r.claims.name, "Ada L");
        let none = Claims {
            subject: "1".into(),
            ..Default::default()
        };
        assert!(m.result(&st, none, String::new()).is_err());
    }
}
