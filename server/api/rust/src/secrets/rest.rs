//! What the Azure and Google clients share: an HTTP client, and a token that is fetched again
//! shortly before it runs out or when a call is refused.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures::future::BoxFuture;
use reqwest::{Method, StatusCode};
use serde_json::Value;
use tokio::sync::Mutex;

fn builder() -> reqwest::ClientBuilder {
    // None of these services redirects, and a redirect would take a sign-in's body along.
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
}

pub fn http() -> Result<reqwest::Client> {
    builder().build().context("http client")
}

/// For the machine's own metadata service. Through the proxy of HTTP_PROXY it would be the
/// proxy's machine that answers, or nothing.
pub fn direct() -> Result<reqwest::Client> {
    builder().no_proxy().build().context("http client")
}

/// An access token and the seconds it lives.
pub type Fetched = (String, u64);

pub trait Login: Send + Sync {
    fn login<'a>(&'a self, http: &'a reqwest::Client) -> BoxFuture<'a, Result<Fetched>>;
}

pub struct Api {
    pub http: reqwest::Client,
    login: Box<dyn Login>,
    token: Mutex<Option<(String, Instant)>>,
}

impl Api {
    pub fn new(login: Box<dyn Login>) -> Result<Api> {
        Ok(Api {
            http: http()?,
            login,
            token: Mutex::new(None),
        })
    }

    /// The token to send; `again` signs in anew.
    pub async fn token(&self, again: bool) -> Result<String> {
        let mut held = self.token.lock().await;
        if let Some((token, until)) = held.as_ref()
            && !again
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let (token, lives) = self.login.login(&self.http).await?;
        let until = Instant::now() + Duration::from_secs(lives.saturating_sub(60));
        *held = Some((token.clone(), until));
        Ok(token)
    }

    /// One call. A 401 signs in again and sends it once more.
    pub async fn call(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, String)> {
        let mut again = false;
        loop {
            let mut req = self
                .http
                .request(method.clone(), url)
                .bearer_auth(self.token(again).await?);
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req.send().await.with_context(|| format!("call {url}"))?;
            let status = resp.status();
            if status == StatusCode::UNAUTHORIZED && !again {
                again = true;
                continue;
            }
            return Ok((status, resp.text().await.unwrap_or_default()));
        }
    }
}

/// The JSON of a successful answer. A refusal reports the service's error message only, never
/// the whole body.
pub fn answer(url: &str, status: StatusCode, text: &str) -> Result<Value> {
    if !status.is_success() {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let message = v["error"]["message"]
            .as_str()
            .or_else(|| v["error_description"].as_str())
            .unwrap_or("");
        bail!("{url}: HTTP {status} {message}");
    }
    // The parser's message can quote the body.
    serde_json::from_str(text).map_err(|_| anyhow::anyhow!("{url}: the answer isn't JSON"))
}

/// The token of a token endpoint's answer. Azure's metadata service sends expires_in as text.
pub fn fetched(v: &Value) -> Result<Fetched> {
    let token = v["access_token"]
        .as_str()
        .context("no access_token in the answer")?;
    let lives = v["expires_in"]
        .as_u64()
        .or_else(|| v["expires_in"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(300);
    Ok((token.to_string(), lives))
}
