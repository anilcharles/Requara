//! SAML 2.0 sign-in (internal/auth/saml.go). The SAML steps (the AuthnRequest, checking the
//! signed response, the service provider metadata) run in the Go sidecar server/spec-tools
//! (saml-authn, saml-finish, saml-metadata, saml-idp-metadata), which uses the same library as
//! the Go server, so the two servers accept and refuse the same responses. This file builds the
//! sidecar's input from the provider settings and reads its answers.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::claims::Claims;
use crate::config_providers::AuthProvider;
use crate::spec::sidecar;

pub struct SamlProvider {
    cfg: AuthProvider,
    frontend: String,
    /// The identity provider's metadata XML, once read from its URL or file. A failed read is
    /// tried again at the next sign-in, and what was read once a response is signed by a
    /// certificate it doesn't have.
    idp_xml: Mutex<Metadata>,
}

#[derive(Default)]
struct Metadata {
    xml: Option<String>,
    /// When it was last read again. Anyone can post a response, so not for each one.
    renewed: Option<Instant>,
}

/// The least time between two reads for a certificate that isn't known.
const RENEW_AFTER: Duration = Duration::from_secs(60);

impl SamlProvider {
    pub fn new(cfg: AuthProvider, frontend: &str) -> Self {
        SamlProvider {
            cfg,
            frontend: frontend.to_string(),
            idp_xml: Mutex::default(),
        }
    }

    /// Where the identity provider posts its response.
    pub fn acs_url(&self) -> String {
        format!("{}/auth/saml/{}/acs", self.frontend, self.cfg.id)
    }

    /// This service provider's entity ID: the configured one, else its metadata address.
    pub fn entity_id(&self) -> String {
        if self.cfg.saml_entity_id.is_empty() {
            format!("{}/auth/saml/{}/metadata", self.frontend, self.cfg.id)
        } else {
            self.cfg.saml_entity_id.clone()
        }
    }

    /// Loads the identity provider's metadata and builds the service provider, to find out at
    /// start whether it works (Go does this in the background at start).
    pub async fn warm(&self) -> Result<(), String> {
        self.metadata().await.map(|_| ())
    }

    pub fn name(&self) -> &str {
        &self.cfg.name
    }

    /// The settings the sidecar reads (its samlProviderIn).
    fn input(&self, idp_xml: Option<&str>) -> Value {
        let c = &self.cfg;
        json!({
            "id": c.id,
            "name": c.name,
            "trustEmail": c.trust_email,
            "metadataUrl": c.saml_metadata_url,
            "metadataFile": c.saml_metadata_file,
            "ssoUrl": c.saml_sso_url,
            "idpEntityId": c.saml_idp_entity_id,
            "idpCert": c.saml_idp_cert,
            "entityId": c.saml_entity_id,
            "spCertFile": c.saml_sp_cert_file,
            "spKeyFile": c.saml_sp_key_file,
            "emailAttrs": c.saml_email_attrs,
            "nameAttrs": c.saml_name_attrs,
            "groupsAttrs": c.saml_groups_attrs,
            "frontend": self.frontend,
            "idpMetadataXml": idp_xml.unwrap_or(""),
        })
    }

    /// The identity provider's metadata when it comes from a URL or file; a provider set up
    /// by certificate has none.
    async fn idp_metadata(&self) -> Result<Option<String>, String> {
        if self.cfg.saml_metadata_url.is_empty() && self.cfg.saml_metadata_file.is_empty() {
            return Ok(None);
        }
        let mut cached = self.idp_xml.lock().await;
        if let Some(x) = cached.xml.as_ref() {
            return Ok(Some(x.clone()));
        }
        let xml = self.read_metadata().await?;
        cached.xml = Some(xml.clone());
        Ok(Some(xml))
    }

    async fn read_metadata(&self) -> Result<String, String> {
        let out = call("saml-idp-metadata", &self.input(None))
            .await
            .map_err(|e| format!("can't load {} SAML metadata: {}", self.cfg.name, e.text))?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// The metadata read again, when it isn't what `used` was: the identity provider has a new
    /// certificate. None when there is nothing newer, or it was looked for a moment ago.
    async fn newer_metadata(&self, used: &str) -> Option<String> {
        let mut cached = self.idp_xml.lock().await;
        // Another sign-in may have read it while this one was checked.
        if let Some(x) = cached.xml.as_ref().filter(|x| *x != used) {
            return Some(x.clone());
        }
        if cached.renewed.is_some_and(|t| t.elapsed() < RENEW_AFTER) {
            return None;
        }
        cached.renewed = Some(Instant::now());
        match self.read_metadata().await {
            Ok(xml) if xml != used => {
                tracing::info!(provider = %self.cfg.id, "SAML metadata changed");
                cached.xml = Some(xml.clone());
                Some(xml)
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "SAML metadata");
                None
            }
        }
    }

    /// The identity provider's sign-in address with an AuthnRequest, and the request ID the
    /// response must answer.
    pub async fn auth_url(&self, relay_state: &str) -> Result<(String, String), String> {
        let xml = self.idp_metadata().await?;
        let out = call(
            "saml-authn",
            &json!({"provider": self.input(xml.as_deref()), "relayState": relay_state}),
        )
        .await?;
        let v: Value = serde_json::from_slice(&out).map_err(|e| e.to_string())?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Ok((s("url"), s("requestId")))
    }

    /// Checks the posted form against the request ID and returns the person's claims.
    pub async fn finish(&self, request_id: &str, form: &str) -> Result<Claims, String> {
        let xml = self.idp_metadata().await?;
        let check = async |xml: Option<&str>| {
            let input = json!({"provider": self.input(xml), "requestId": request_id, "form": form});
            call("saml-finish", &input).await
        };
        let mut out = check(xml.as_deref()).await;
        if out.as_ref().is_err_and(|e| e.code == UNTRUSTED_CERT)
            && let Some(used) = &xml
            && let Some(newer) = self.newer_metadata(used).await
        {
            out = check(Some(&newer)).await;
        }
        let out = out?;
        let v: Value = serde_json::from_slice(&out).map_err(|e| e.to_string())?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let list = |k: &str| -> Vec<String> {
            v[k].as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        Ok(Claims {
            subject: s("subject"),
            email: s("email"),
            name: s("name"),
            username: s("username"),
            given_name: s("givenName"),
            family_name: s("familyName"),
            roles: list("roles"),
            groups: list("groups"),
            email_verified: v["emailVerified"].as_bool().unwrap_or(false),
        })
    }

    /// This service provider's metadata XML, to give the identity provider.
    pub async fn metadata(&self) -> Result<Vec<u8>, String> {
        let xml = self.idp_metadata().await?;
        Ok(call("saml-metadata", &self.input(xml.as_deref())).await?)
    }
}

/// The code of a response signed by a certificate the metadata doesn't have.
const UNTRUSTED_CERT: &str = "untrusted_cert";

/// A failed sidecar command: its message, as the Go server would word it, and its code, if any.
#[derive(Debug)]
struct Failure {
    code: String,
    text: String,
}

impl From<Failure> for String {
    fn from(f: Failure) -> String {
        f.text
    }
}

/// Runs one sidecar command. A refusal is JSON on stderr ({"code","error"}); anything else is
/// "spec-tools: message".
async fn call(cmd: &str, input: &Value) -> Result<Vec<u8>, Failure> {
    let bin = sidecar::binary();
    let failed = |e: String| failure(&e);
    let stdin = serde_json::to_vec(input).map_err(|e| failed(e.to_string()))?;
    sidecar::run(&bin, &[cmd], stdin).await.map_err(failed)
}

fn failure(stderr: &str) -> Failure {
    if let Ok(v) = serde_json::from_str::<Value>(stderr)
        && let Some(m) = v["error"].as_str()
    {
        return Failure {
            code: v["code"].as_str().unwrap_or_default().into(),
            text: m.into(),
        };
    }
    Failure {
        code: String::new(),
        text: stderr
            .strip_prefix("spec-tools: ")
            .unwrap_or(stderr)
            .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_text(stderr: &str) -> String {
        failure(stderr).text
    }

    #[test]
    fn a_refusal_is_the_message_in_the_json() {
        assert_eq!(
            error_text(r#"{"code":"untrusted_cert","error":"Corp sign-in response rejected: x"}"#),
            "Corp sign-in response rejected: x"
        );
        assert_eq!(
            failure(r#"{"code":"untrusted_cert","error":"x"}"#).code,
            UNTRUSTED_CERT
        );
    }

    #[test]
    fn other_failures_lose_the_tool_name() {
        assert_eq!(
            error_text("spec-tools: can't load Corp SAML metadata: boom"),
            "can't load Corp SAML metadata: boom"
        );
        assert_eq!(error_text("no such file"), "no such file");
    }
}
