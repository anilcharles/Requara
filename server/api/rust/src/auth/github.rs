//! GitHub sign-in (internal/auth/github.go). GitHub speaks OAuth 2, not OpenID
//! Connect, so the person's details come from its REST API: the profile, the
//! primary verified email, and organizations and teams as groups
//! ("acme", "acme/platform"). Errors are the Go server's messages.

use std::collections::BTreeMap;

use reqwest::{StatusCode, header};
use serde::{Deserialize, de::DeserializeOwned};

use super::{LoginState, claims::Claims, claims::fold_eq, fetch_token, query, s256_challenge};
use crate::config_providers::AuthProvider;

pub struct GitHubProvider {
    cfg: AuthProvider,
    redirect: String,
    http: reqwest::Client,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct User {
    id: i64,
    login: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Email {
    email: String,
    primary: bool,
    verified: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Org {
    login: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Team {
    slug: String,
    organization: Org,
}

impl GitHubProvider {
    pub fn new(cfg: AuthProvider, redirect: &str, http: reqwest::Client) -> Self {
        Self {
            cfg,
            redirect: redirect.to_string(),
            http,
        }
    }

    /// The authorize URL the browser is sent to, with PKCE and an optional login hint.
    pub fn auth_url(&self, st: &LoginState, login_hint: &str) -> String {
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
        v.insert("code_challenge".to_string(), s256_challenge(&st.verifier));
        v.insert("code_challenge_method".to_string(), "S256".to_string());
        if !login_hint.is_empty() {
            v.insert("login".to_string(), login_hint.to_string());
        }
        format!(
            "{}/login/oauth/authorize?{}",
            self.cfg.github_url,
            query::encode(&v)
        )
    }

    /// Trades the code for the person's claims. GitHub has no ID token, so the
    /// second value of the Go function (the raw ID token) is always empty here.
    pub async fn exchange(&self, code: &str, st: &LoginState) -> Result<Claims, String> {
        let token = self
            .token(code, &st.verifier)
            .await
            .map_err(|e| format!("GitHub code exchange: {e}"))?;
        let user: User = self.get(&token, "/user").await?;
        let emails: Vec<Email> = self.get(&token, "/user/emails").await?;
        let mut cl = Claims {
            subject: user.id.to_string(),
            username: user.login.unwrap_or_default(),
            name: user.name.unwrap_or_default(),
            ..Default::default()
        };
        for e in &emails {
            if e.primary && e.verified {
                cl.email = e.email.clone();
                cl.email_verified = true;
            }
        }
        if cl.email.is_empty() {
            return Err("your GitHub account has no verified primary email".into());
        }

        // Organizations and teams become groups. They need the read:org scope;
        // without it GitHub just returns nothing.
        let orgs: Vec<Org> = self
            .get(&token, "/user/orgs?per_page=100")
            .await
            .unwrap_or_default();
        cl.groups.extend(orgs.iter().map(|o| o.login.clone()));
        let teams: Vec<Team> = self
            .get(&token, "/user/teams?per_page=100")
            .await
            .unwrap_or_default();
        cl.groups.extend(
            teams
                .iter()
                .map(|t| format!("{}/{}", t.organization.login, t.slug)),
        );

        let allowed = &self.cfg.allowed_orgs;
        if !allowed.is_empty()
            && !orgs
                .iter()
                .any(|o| allowed.iter().any(|a| fold_eq(a, &o.login)))
        {
            return Err(format!(
                "sign in with a GitHub account in {} (and allow Requara to see that organization)",
                allowed.join(" or ")
            ));
        }
        Ok(cl)
    }

    /// GitHub has no single sign-out to send people to.
    pub fn logout_url(&self, _id_token: &str, return_to: &str) -> String {
        return_to.to_string()
    }

    /// The OAuth code exchange with the PKCE verifier.
    async fn token(&self, code: &str, verifier: &str) -> Result<String, String> {
        let mut form = vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code.to_string()),
        ];
        if !self.redirect.is_empty() {
            form.push(("redirect_uri", self.redirect.clone()));
        }
        form.push(("code_verifier", verifier.to_string()));
        let tok = fetch_token(
            &self.http,
            &format!("{}/login/oauth/access_token", self.cfg.github_url),
            &self.cfg.client_id,
            &self.cfg.client_secret,
            &form,
        )
        .await?;
        Ok(tok.access_token)
    }

    /// A GET on the REST API. Errors name the path as the Go server does.
    async fn get<T: DeserializeOwned>(&self, token: &str, path: &str) -> Result<T, String> {
        let res = self
            .http
            .get(format!("{}{path}", self.cfg.github_api))
            .header(header::ACCEPT, "application/vnd.github+json")
            .bearer_auth(token)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = res.status();
        if status != StatusCode::OK {
            return Err(format!("GitHub {path}: {}", status_line(status)));
        }
        res.json::<T>().await.map_err(|e| e.to_string())
    }
}

/// "401 Unauthorized", as net/http's Response.Status.
fn status_line(s: StatusCode) -> String {
    format!("{} {}", s.as_u16(), s.canonical_reason().unwrap_or(""))
}
