//! S3-compatible object storage (internal/storage/s3.go): large response bodies are kept
//! here (SeaweedFS locally) so the Postgres rows stay small. Requests are signed with SigV4
//! (headers, path-style addressing) as the Go client signs them.

use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use aws_credential_types::Credentials;
use aws_sigv4::{
    http_request::{
        PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
        sign,
    },
    sign::v4::SigningParams as V4Params,
};
use reqwest::{Method, StatusCode};

const REGION: &str = "us-east-1";
const SERVICE: &str = "s3";

pub struct S3 {
    http: reqwest::Client,
    /// scheme://host:port, no trailing slash.
    base: String,
    /// host:port, as it is signed.
    host: String,
    bucket: String,
    access: String,
    secret: String,
}

impl S3 {
    /// Connects to the endpoint (host:port, as the Go server takes it) and makes the bucket
    /// when it is not there. A bucket that exists is left alone with what is in it.
    pub async fn new(
        endpoint: &str,
        access: &str,
        secret: &str,
        bucket: &str,
        secure: bool,
    ) -> Result<Self> {
        if endpoint.is_empty() || endpoint.contains('/') || endpoint.contains(char::is_whitespace) {
            bail!("storage endpoint {endpoint:?} is not host:port");
        }
        let scheme = if secure { "https" } else { "http" };
        let base = format!("{scheme}://{endpoint}");
        url::Url::parse(&base).with_context(|| format!("storage endpoint {endpoint:?}"))?;
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .context("http client")?;
        let s = Self {
            http,
            base,
            host: endpoint.to_string(),
            bucket: bucket.to_string(),
            access: access.to_string(),
            secret: secret.to_string(),
        };
        let (status, body) = s.send(Method::HEAD, None, Vec::new(), None).await?;
        match status {
            st if st.is_success() => {}
            StatusCode::NOT_FOUND => {
                let (st, body) = s.send(Method::PUT, None, Vec::new(), None).await?;
                if !st.is_success() {
                    bail!("make bucket {bucket}: {}", describe(st, &body));
                }
            }
            st => bail!("bucket {bucket}: {}", describe(st, &body)),
        }
        Ok(s)
    }

    pub async fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<()> {
        let (st, resp) = self
            .send(Method::PUT, Some(key), body.to_vec(), Some(content_type))
            .await?;
        if !st.is_success() {
            bail!("put {key}: {}", describe(st, &resp));
        }
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let (st, body) = self.send(Method::GET, Some(key), Vec::new(), None).await?;
        if !st.is_success() {
            bail!("get {key}: {}", describe(st, &body));
        }
        Ok(body)
    }

    /// Deleting what is not there is not an error (S3 answers 204 either way).
    pub async fn delete(&self, key: &str) -> Result<()> {
        let (st, body) = self
            .send(Method::DELETE, Some(key), Vec::new(), None)
            .await?;
        if !st.is_success() {
            bail!("delete {key}: {}", describe(st, &body));
        }
        Ok(())
    }

    /// One signed request to the bucket, or to one of its objects.
    async fn send(
        &self,
        method: Method,
        key: Option<&str>,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let path = match key {
            Some(k) => format!("/{}/{}", self.bucket, encode_key(k)),
            None => format!("/{}", self.bucket),
        };
        let url = format!("{}{path}", self.base);

        let identity = Credentials::new(&self.access, &self.secret, None, None, "requara").into();
        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        let params = V4Params::builder()
            .identity(&identity)
            .region(REGION)
            .name(SERVICE)
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .context("signing parameters")?
            .into();
        let headers = [("host", self.host.as_str())];
        let signable = SignableRequest::new(
            method.as_str(),
            url.as_str(),
            headers.into_iter(),
            SignableBody::Bytes(&body),
        )
        .context("signable request")?;
        let (instructions, _) = sign(signable, &params).context("sign")?.into_parts();

        let mut req = self.http.request(method, &url);
        for (name, value) in instructions.headers() {
            req = req.header(name, value);
        }
        if let Some(ct) = content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        let resp = req.body(body).send().await.context("storage request")?;
        let status = resp.status();
        let bytes = resp.bytes().await.context("storage response")?.to_vec();
        Ok((status, bytes))
    }
}

/// An S3 error for a log or an error text: the status and the error code from the XML body.
fn describe(status: StatusCode, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    match (text.find("<Code>"), text.find("</Code>")) {
        (Some(a), Some(b)) if a < b => format!("{status} {}", &text[a + 6..b]),
        _ => status.to_string(),
    }
}

/// An object key as S3 wants it in the path: unreserved characters and / stay, the rest is
/// percent-encoded once.
fn encode_key(key: &str) -> String {
    const SAFE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b'/');
    percent_encoding::utf8_percent_encode(key, SAFE).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::{Request, State},
        http::{HeaderMap, Method, StatusCode, header},
        response::Response,
    };
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    // The fake keeps buckets and objects in memory; it checks that a call is signed,
    // not the signature itself. It answers with the S3 error XML the client reads.
    #[derive(Default)]
    struct Fake {
        buckets: HashMap<String, HashMap<String, (Vec<u8>, String)>>,
        calls: Vec<String>,
        fail: Option<StatusCode>,
    }

    type Shared = Arc<Mutex<Fake>>;

    fn s3_error(status: StatusCode, code: &str) -> Response {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/xml")
            .body(Body::from(format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Error><Code>{code}</Code><Message>{code}</Message></Error>"#
            )))
            .unwrap()
    }

    fn ok(status: StatusCode) -> Response {
        Response::builder()
            .status(status)
            .body(Body::empty())
            .unwrap()
    }

    async fn serve(State(f): State<Shared>, req: Request) -> Response {
        let (parts, body) = req.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap().to_vec();
        let method: Method = parts.method.clone();
        let path = parts.uri.path().to_string();
        let query = parts.uri.query().unwrap_or("").to_string();
        let mut f = f.lock().unwrap();
        f.calls.push(format!("{method} {path}"));
        if let Some(status) = f.fail {
            return s3_error(status, "AccessDenied");
        }
        if !auth_ok(&parts.headers) {
            return s3_error(StatusCode::FORBIDDEN, "AccessDenied");
        }
        let trimmed = path.trim_start_matches('/');
        let (bucket, key) = match trimmed.split_once('/') {
            Some((b, k)) => (
                b.to_string(),
                percent_encoding::percent_decode_str(k)
                    .decode_utf8_lossy()
                    .into_owned(),
            ),
            None => (trimmed.to_string(), String::new()),
        };
        if key.is_empty() {
            return match method {
                Method::PUT => {
                    f.buckets.insert(bucket, HashMap::new());
                    ok(StatusCode::OK)
                }
                _ if !f.buckets.contains_key(&bucket) => s3_error(StatusCode::NOT_FOUND, "NoSuchBucket"),
                Method::GET if query.contains("location") => Response::builder()
                    .header(header::CONTENT_TYPE, "application/xml")
                    .body(Body::from(r#"<?xml version="1.0" encoding="UTF-8"?><LocationConstraint xmlns="http://s3.amazonaws.com/doc/2006-03-01/"></LocationConstraint>"#))
                    .unwrap(),
                _ => ok(StatusCode::OK),
            };
        }
        if !f.buckets.contains_key(&bucket) {
            return s3_error(StatusCode::NOT_FOUND, "NoSuchBucket");
        }
        match method {
            Method::PUT => {
                let ct = parts
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                f.buckets
                    .get_mut(&bucket)
                    .unwrap()
                    .insert(key, (body.clone(), ct));
                ok(StatusCode::OK)
            }
            Method::GET | Method::HEAD => {
                let Some((data, ct)) = f.buckets[&bucket].get(&key).cloned() else {
                    return s3_error(StatusCode::NOT_FOUND, "NoSuchKey");
                };
                let mut resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, ct)
                    .header(header::CONTENT_LENGTH, data.len());
                resp = resp.header("ETag", "\"x\"");
                let body = if method == Method::GET {
                    Body::from(data)
                } else {
                    Body::empty()
                };
                resp.body(body).unwrap()
            }
            Method::DELETE => {
                f.buckets.get_mut(&bucket).unwrap().remove(&key);
                ok(StatusCode::NO_CONTENT)
            }
            _ => s3_error(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed"),
        }
    }

    fn auth_ok(h: &HeaderMap) -> bool {
        h.get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("AWS4-HMAC-SHA256 Credential=test-access/"))
    }

    /// Starts the fake on a free port; returns its host:port and its state.
    async fn fake() -> (String, Shared) {
        let state: Shared = Arc::new(Mutex::new(Fake::default()));
        let app = Router::new().fallback(serve).with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (addr, state)
    }

    fn object(f: &Shared, bucket: &str, key: &str) -> Option<(Vec<u8>, String)> {
        f.lock().unwrap().buckets.get(bucket)?.get(key).cloned()
    }

    #[tokio::test]
    async fn new_creates_the_bucket_once() {
        let (ep, f) = fake().await;
        S3::new(&ep, "test-access", "test-secret", "requara", false)
            .await
            .unwrap();
        assert!(
            f.lock().unwrap().buckets.contains_key("requara"),
            "the bucket was not created"
        );

        // A bucket that is already there is left alone, with what is in it.
        f.lock()
            .unwrap()
            .buckets
            .get_mut("requara")
            .unwrap()
            .insert("kept".into(), (b"x".to_vec(), String::new()));
        f.lock().unwrap().calls.clear();
        let s = S3::new(&ep, "test-access", "test-secret", "requara", false)
            .await
            .unwrap();
        assert!(
            f.lock()
                .unwrap()
                .calls
                .iter()
                .all(|c| !c.starts_with("PUT ")),
            "the existing bucket was created again"
        );
        assert_eq!(s.get("kept").await.unwrap(), b"x");
    }

    #[tokio::test]
    async fn put_get_delete() {
        let (ep, f) = fake().await;
        let s = S3::new(&ep, "test-access", "test-secret", "requara", false)
            .await
            .unwrap();
        let big = "0123456789abcdef".repeat(20000).into_bytes(); // 320 KB
        let bodies: Vec<(&str, Vec<u8>)> = vec![
            (
                "history/7c1f9d0e",
                "{\"ok\":true,\"name\":\"Zoë ✓\"}".as_bytes().to_vec(),
            ),
            ("history/empty", vec![]),
            ("history/binary", vec![0, 1, 2, 255, 254, b'\r', b'\n', 0]),
            ("history/large one", big),
        ];
        for (key, body) in &bodies {
            s.put(key, body, "application/octet-stream").await.unwrap();
            let stored = object(&f, "requara", key).expect("stored");
            assert_eq!(&stored.0, body, "{key}");
            assert_eq!(stored.1, "application/octet-stream", "{key}");
            assert_eq!(&s.get(key).await.unwrap(), body, "{key}");
        }
        // Put again replaces.
        s.put("history/7c1f9d0e", b"second", "text/plain")
            .await
            .unwrap();
        assert_eq!(s.get("history/7c1f9d0e").await.unwrap(), b"second");

        s.delete("history/7c1f9d0e").await.unwrap();
        assert!(object(&f, "requara", "history/7c1f9d0e").is_none());
        assert!(s.get("history/7c1f9d0e").await.is_err());
        assert_eq!(
            s.get("history/binary").await.unwrap(),
            bodies[2].1,
            "delete took another object"
        );
        s.delete("history/never-there").await.unwrap();
    }

    #[tokio::test]
    async fn get_missing_is_no_such_key() {
        let (ep, _f) = fake().await;
        let s = S3::new(&ep, "test-access", "test-secret", "requara", false)
            .await
            .unwrap();
        let err = s.get("history/none").await.unwrap_err();
        assert!(format!("{err:#}").contains("NoSuchKey"), "{err:#}");
    }

    #[tokio::test]
    async fn errors_are_returned() {
        let (ep, f) = fake().await;
        let s = S3::new(&ep, "test-access", "test-secret", "requara", false)
            .await
            .unwrap();
        f.lock().unwrap().fail = Some(StatusCode::FORBIDDEN);
        assert!(s.put("k", b"v", "text/plain").await.is_err());
        assert!(s.get("k").await.is_err());
        assert!(s.delete("k").await.is_err());
        assert!(
            S3::new(&ep, "test-access", "test-secret", "requara", false)
                .await
                .is_err()
        );

        assert!(
            S3::new("http://not a host", "a", "b", "requara", false)
                .await
                .is_err()
        );
        assert!(
            S3::new("127.0.0.1:1", "a", "b", "requara", false)
                .await
                .is_err()
        );
    }
}
