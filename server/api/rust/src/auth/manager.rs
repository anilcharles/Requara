//! The configured sign-in providers (auth.go's Manager): the list the sign-in
//! screens show, a provider's settings, and the provider's logout address.
//! The sign-in flows themselves (login, callback, SAML, email links) are not
//! here yet.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;

use crate::config_providers::AuthProvider;

use super::oidc::OidcProvider;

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
}

impl Manager {
    /// Holds every configured provider, in the configured order.
    pub fn new(providers: Vec<AuthProvider>, frontend_url: &str, http: reqwest::Client) -> Self {
        let redirect = format!("{frontend_url}/auth/callback");
        let mut m = Manager {
            order: Vec::new(),
            cfgs: HashMap::new(),
            oidc: HashMap::new(),
        };
        for c in providers {
            if c.kind == "oidc" {
                m.oidc.insert(
                    c.id.clone(),
                    Arc::new(OidcProvider::new(c.clone(), &redirect, http.clone())),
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
}
