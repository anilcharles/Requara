//! OpenID Connect sign-in (internal/auth/oidc.go): discovery, the authorize URL
//! (PKCE and a nonce), the code exchange, the ID token check (signature,
//! audience, expiry, issuer unless skip_issuer_check, nonce), userinfo for the
//! claims some providers keep there, and the logout URL. Errors are the Go
//! server's messages where the text is ours; the library's own are wrapped.

use std::{
    collections::BTreeMap,
    str::FromStr,
    sync::{Arc, RwLock},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openidconnect::{
    ClaimsVerificationError, ClientId, IdTokenVerifier, IssuerUrl, JsonWebKey, JsonWebKeySetUrl,
    Nonce, SignatureVerificationError,
    core::{CoreIdToken, CoreJsonWebKey, CoreJsonWebKeySet, CoreJwsSigningAlgorithm},
};
use serde_json::{Map, Value};

use super::{
    LoginState,
    claims::{Claims, claim_strings},
    fetch_token, query, s256_challenge,
};
use crate::config_providers::AuthProvider;

/// What discovery gives: the endpoints and the keys the ID tokens are checked with.
struct Discovered {
    auth_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: Option<String>,
    end_session: String,
    jwks_uri: String,
    kids: Vec<String>,
    algs: Vec<CoreJwsSigningAlgorithm>,
    verifier: IdTokenVerifier<'static, CoreJsonWebKey>,
}

pub struct OidcProvider {
    cfg: AuthProvider,
    redirect: String,
    http: reqwest::Client,
    discovered: RwLock<Option<Arc<Discovered>>>,
    discover_lock: tokio::sync::Mutex<()>,
}

/// The standard claims of the ID token that the sign-in reads (oidc.go idClaims).
#[derive(Debug, Default)]
pub struct IdClaims {
    pub subject: String,
    pub email: String,
    pub name: String,
    pub username: String,
    pub given_name: String,
    pub family_name: String,
    pub nonce: String,
}

/// The sign-in's mapping of a verified ID token and the userinfo merged into all
/// (oidc.go oidcClaims): the provider's email and roles rules.
pub fn oidc_claims(
    cfg: &AuthProvider,
    std: &IdClaims,
    all: &Map<String, Value>,
) -> Result<Claims, String> {
    let mut cl = Claims {
        subject: std.subject.clone(),
        email: std.email.clone(),
        name: std.name.clone(),
        username: std.username.clone(),
        given_name: std.given_name.clone(),
        family_name: std.family_name.clone(),
        roles: claim_strings(all, &cfg.roles_claims),
        groups: claim_strings(all, &cfg.groups_claims),
        email_verified: false,
    };
    if cl.email.is_empty() {
        cl.email = all
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
    }
    match all.get("email_verified").and_then(Value::as_bool) {
        Some(false) => {
            return Err(format!("verify your email address with {} first", cfg.name));
        }
        Some(true) => cl.email_verified = true,
        None => {}
    }
    if cfg.trust_email {
        cl.email_verified = true;
    }
    if cl.email.is_empty() && cl.username.contains('@') {
        cl.email = cl.username.clone(); // Entra ID: preferred_username is the UPN
    }
    Ok(cl)
}

impl OidcProvider {
    pub fn new(cfg: AuthProvider, redirect: &str, http: reqwest::Client) -> Self {
        Self {
            cfg,
            redirect: redirect.to_string(),
            http,
            discovered: RwLock::new(None),
            discover_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Looks the issuer up now (Go's discover, run at start).
    pub async fn warm(&self) -> Result<(), String> {
        self.discover().await.map(|_| ())
    }

    fn cached(&self) -> Option<Arc<Discovered>> {
        self.discovered.read().ok().and_then(|g| g.clone())
    }

    /// Discovery happens on first use, and again on the next sign-in if the
    /// provider could not be reached.
    async fn discover(&self) -> Result<Arc<Discovered>, String> {
        if let Some(d) = self.cached() {
            return Ok(d);
        }
        let _guard = self.discover_lock.lock().await;
        if let Some(d) = self.cached() {
            return Ok(d);
        }
        let d =
            Arc::new(self.fetch_discovery().await.map_err(|e| {
                format!("can't reach {} ({}): {e}", self.cfg.name, self.cfg.issuer)
            })?);
        if let Ok(mut g) = self.discovered.write() {
            *g = Some(d.clone());
        }
        Ok(d)
    }

    async fn fetch_discovery(&self) -> Result<Discovered, String> {
        // The backend reaches the provider at another address than browsers, or
        // (Microsoft multi-tenant) the metadata names "{tenantid}" as issuer.
        let lenient = (!self.cfg.discovery_url.is_empty()
            && self.cfg.discovery_url != self.cfg.issuer)
            || self.cfg.skip_issuer_check;
        let from =
            if !self.cfg.discovery_url.is_empty() && self.cfg.discovery_url != self.cfg.issuer {
                self.cfg.discovery_url.clone()
            } else {
                self.cfg.issuer.clone()
            };
        let url = format!(
            "{}/.well-known/openid-configuration",
            from.trim_end_matches('/')
        );
        let res = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("{url}: {}", res.status()));
        }
        let mut doc: Map<String, Value> = res.json().await.map_err(|e| e.to_string())?;
        let issuer = doc
            .get("issuer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !lenient && issuer != self.cfg.issuer {
            return Err(format!(
                "oidc: issuer did not match the issuer returned by provider, expected {:?} got {:?}",
                self.cfg.issuer, issuer
            ));
        }
        doc.insert("issuer".into(), Value::String(self.cfg.issuer.clone()));
        let text = |k: &str| {
            doc.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let jwks_uri = text("jwks_uri");
        let algs = signing_algs(&doc);
        let (verifier, kids) = self.verifier(&jwks_uri, algs.clone()).await?;
        let userinfo = text("userinfo_endpoint");
        Ok(Discovered {
            auth_endpoint: text("authorization_endpoint"),
            token_endpoint: text("token_endpoint"),
            userinfo_endpoint: (!userinfo.is_empty()).then_some(userinfo),
            end_session: text("end_session_endpoint"),
            jwks_uri,
            kids,
            algs,
            verifier,
        })
    }

    /// The ID token verifier for the keys at jwks_uri, and the key ids they hold.
    async fn verifier(
        &self,
        jwks_uri: &str,
        algs: Vec<CoreJwsSigningAlgorithm>,
    ) -> Result<(IdTokenVerifier<'static, CoreJsonWebKey>, Vec<String>), String> {
        let uri = JsonWebKeySetUrl::new(jwks_uri.to_string()).map_err(|e| e.to_string())?;
        let jwks: CoreJsonWebKeySet = CoreJsonWebKeySet::fetch_async(&uri, &self.http)
            .await
            .map_err(|e| e.to_string())?;
        let kids = jwks
            .keys()
            .iter()
            .filter_map(|k| k.key_id().map(|id| id.as_str().to_string()))
            .collect();
        let issuer_url = IssuerUrl::new(self.cfg.issuer.clone()).map_err(|e| e.to_string())?;
        let verifier = IdTokenVerifier::new_public_client(
            ClientId::new(self.cfg.client_id.clone()),
            issuer_url,
            jwks,
        )
        // go-oidc needs only the client id among the audiences; the other
        // audiences are not refused.
        .set_allowed_algs(algs)
        .set_other_audience_verifier_fn(|_| true)
        .require_issuer_match(!self.cfg.skip_issuer_check);
        Ok((verifier, kids))
    }

    /// Fetches the keys again (a token signed with a key the cache lacks: a
    /// rotation), as go-oidc's remote key set does.
    async fn refresh_keys(&self, d: &Discovered) -> Result<Arc<Discovered>, String> {
        let (verifier, kids) = self.verifier(&d.jwks_uri, d.algs.clone()).await?;
        let fresh = Arc::new(Discovered {
            auth_endpoint: d.auth_endpoint.clone(),
            token_endpoint: d.token_endpoint.clone(),
            userinfo_endpoint: d.userinfo_endpoint.clone(),
            end_session: d.end_session.clone(),
            jwks_uri: d.jwks_uri.clone(),
            kids,
            algs: d.algs.clone(),
            verifier,
        });
        if let Ok(mut g) = self.discovered.write() {
            *g = Some(fresh.clone());
        }
        Ok(fresh)
    }

    /// The authorize URL the browser is sent to (PKCE, the nonce, a login hint).
    pub async fn auth_url(&self, st: &LoginState, login_hint: &str) -> Result<String, String> {
        let d = self.discover().await?;
        let mut v = BTreeMap::new();
        v.insert("response_type".to_string(), "code".to_string());
        v.insert("client_id".to_string(), self.cfg.client_id.clone());
        if !self.redirect.is_empty() {
            v.insert("redirect_uri".to_string(), self.redirect.clone());
        }
        if !self.cfg.scopes.is_empty() {
            v.insert("scope".to_string(), self.cfg.scopes.join(" "));
        }
        if !st.state.is_empty() {
            v.insert("state".to_string(), st.state.clone());
        }
        v.insert("nonce".to_string(), st.nonce.clone());
        v.insert("code_challenge".to_string(), s256_challenge(&st.verifier));
        v.insert("code_challenge_method".to_string(), "S256".to_string());
        if !login_hint.is_empty() {
            v.insert("login_hint".to_string(), login_hint.to_string());
        }
        Ok(format!("{}?{}", d.auth_endpoint, query::encode(&v)))
    }

    /// Trades the code for the person's claims and the raw ID token.
    pub async fn exchange(&self, code: &str, st: &LoginState) -> Result<(Claims, String), String> {
        let name = &self.cfg.name;
        let d = self.discover().await?;
        let mut form = vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code.to_string()),
        ];
        if !self.redirect.is_empty() {
            form.push(("redirect_uri", self.redirect.clone()));
        }
        form.push(("code_verifier", st.verifier.clone()));
        let tok = fetch_token(
            &self.http,
            &d.token_endpoint,
            &self.cfg.client_id,
            &self.cfg.client_secret,
            &form,
        )
        .await
        .map_err(|e| format!("{name} code exchange: {e}"))?;
        let raw = tok
            .id_token
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{name} sent no id_token"))?;

        let mut d = d;
        let kid = token_kid(&raw);
        if let Some(k) = &kid
            && !d.kids.contains(k)
            && let Ok(fresh) = self.refresh_keys(&d).await
        {
            d = fresh;
        }
        let id = CoreIdToken::from_str(&raw).map_err(|e| format!("verify {name} id_token: {e}"))?;
        // The signature, audience, expiry and issuer are checked here; the nonce
        // is compared below, with the Go server's message. A token without a kid
        // gets one more try with fresh keys, as go-oidc's remote key set does.
        let check = |d: &Discovered| {
            id.claims(&d.verifier, |_: Option<&Nonce>| Ok(()))
                .map(|_| ())
        };
        // A key the cache lacks is fetched again only when no cached key verifies
        // the signature (go-oidc's remote key set): an expired or misaddressed
        // token does not cause a fetch.
        let verified = match check(&d) {
            Err(ClaimsVerificationError::SignatureVerification(e))
                if kid.is_none() && !matches!(e, SignatureVerificationError::DisallowedAlg(_)) =>
            {
                match self.refresh_keys(&d).await {
                    Ok(fresh) => {
                        d = fresh;
                        check(&d)
                    }
                    Err(_) => Err(ClaimsVerificationError::SignatureVerification(e)),
                }
            }
            other => other,
        };
        verified.map_err(|e| format!("verify {name} id_token: {e}"))?;
        let mut all = payload(&raw)?;
        let text = |k: &str| {
            all.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let std = IdClaims {
            subject: text("sub"),
            email: text("email"),
            name: text("name"),
            username: text("preferred_username"),
            given_name: text("given_name"),
            family_name: text("family_name"),
            nonce: text("nonce"),
        };
        if std.nonce != st.nonce {
            return Err("nonce mismatch".into());
        }
        // Some providers put groups and email only in userinfo (Okta, Entra ID).
        // Ask for it, and let the ID token win where both have a claim.
        if let Some(ep) = &d.userinfo_endpoint
            && let Ok(extra) = self.userinfo(ep, &tok.access_token).await
        {
            for (k, v) in extra {
                all.entry(k).or_insert(v);
            }
        }
        let cl = oidc_claims(&self.cfg, &std, &all)?;
        Ok((cl, raw))
    }

    async fn userinfo(&self, url: &str, token: &str) -> Result<Map<String, Value>, String> {
        let res = self
            .http
            .get(url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(res.status().to_string());
        }
        res.json().await.map_err(|e| e.to_string())
    }

    /// The provider's end-session address with the ID token hint, or the app's
    /// own address when the provider has none (or was never reached).
    pub fn logout_url(&self, id_token: &str, return_to: &str) -> String {
        let end = self
            .cached()
            .map(|d| d.end_session.clone())
            .unwrap_or_default();
        if end.is_empty() {
            return return_to.to_string();
        }
        let mut v = BTreeMap::new();
        v.insert(
            "post_logout_redirect_uri".to_string(),
            return_to.to_string(),
        );
        v.insert("client_id".to_string(), self.cfg.client_id.clone());
        if !id_token.is_empty() {
            v.insert("id_token_hint".to_string(), id_token.to_string());
        }
        format!("{end}?{}", query::encode(&v))
    }
}

/// The signing algorithms the ID tokens may use: the discovery document's list,
/// limited to those go-oidc supports; RS256 when none is left (go-oidc's default).
fn signing_algs(doc: &Map<String, Value>) -> Vec<CoreJwsSigningAlgorithm> {
    const SUPPORTED: &[&str] = &[
        "RS256", "RS384", "RS512", "ES256", "ES384", "ES512", "PS256", "PS384", "PS512", "EdDSA",
    ];
    let mut algs: Vec<CoreJwsSigningAlgorithm> = doc
        .get("id_token_signing_alg_values_supported")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|a| SUPPORTED.contains(a))
        .filter_map(|a| serde_json::from_value(Value::String(a.to_string())).ok())
        .collect();
    if algs.is_empty() {
        algs.push(CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256);
    }
    algs
}

/// The key id in a compact JWT's header, if it has one.
fn token_kid(raw: &str) -> Option<String> {
    let head = raw.split('.').next()?;
    let bytes = URL_SAFE_NO_PAD.decode(head).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("kid")?.as_str().map(str::to_string)
}

/// The claims of a compact JWT's payload (already verified by the caller).
fn payload(raw: &str) -> Result<Map<String, Value>, String> {
    let part = raw.split('.').nth(1).ok_or("malformed id_token")?;
    let bytes = URL_SAFE_NO_PAD.decode(part).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

#[allow(dead_code)]
fn _assert_from_str() {
    let _ = CoreIdToken::from_str;
}
