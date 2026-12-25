//! Object storage for large response bodies, S3-compatible or Azure Blob (azure_blob.rs).
//! S3-compatible object storage (internal/storage/s3.go): large response bodies are kept
//! here (SeaweedFS locally) so the Postgres rows stay small. Requests are signed with SigV4
//! (headers, path-style addressing) as the Go client signs them. As minio-go does, the bucket's
//! region is looked up first and used for signing; the signed URL and Host are the ones sent.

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

/// The storage REQUARA_STORAGE_PROVIDER chose for large response bodies.
pub enum Objects {
    S3(S3),
    Azure(crate::azure_blob::AzureBlob),
}

impl Objects {
    pub async fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<()> {
        match self {
            Objects::S3(s) => s.put(key, body, content_type).await,
            Objects::Azure(a) => a.put(key, body, content_type).await,
        }
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        match self {
            Objects::S3(s) => s.get(key).await,
            Objects::Azure(a) => a.get(key).await,
        }
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        match self {
            Objects::S3(s) => s.delete(key).await,
            Objects::Azure(a) => a.delete(key).await,
        }
    }
}

const DEFAULT_REGION: &str = "us-east-1";
const SERVICE: &str = "s3";

pub struct S3 {
    http: reqwest::Client,
    /// scheme://host:port, no trailing slash.
    base: String,
    bucket: String,
    access: String,
    secret: String,
    /// The bucket's region, as minio-go finds it (GetBucketLocation).
    region: String,
}

impl S3 {
    /// Connects to the endpoint (host:port as the Go server took it, or with http:// or
    /// https:// in front, which wins over `secure`) and makes the bucket when it is not there. A bucket that exists is left alone with what is in it.
    pub async fn new(
        endpoint: &str,
        access: &str,
        secret: &str,
        bucket: &str,
        secure: bool,
    ) -> Result<Self> {
        let (secure, endpoint) = match endpoint.split_once("://") {
            Some(("https", rest)) => (true, rest.strip_suffix('/').unwrap_or(rest)),
            Some(("http", rest)) => (false, rest.strip_suffix('/').unwrap_or(rest)),
            _ => (secure, endpoint),
        };
        if endpoint.is_empty() || endpoint.contains('/') || endpoint.contains(char::is_whitespace) {
            bail!("storage endpoint {endpoint:?} is not host:port or https://host");
        }
        let scheme = if secure { "https" } else { "http" };
        let base = format!("{scheme}://{endpoint}");
        url::Url::parse(&base).with_context(|| format!("storage endpoint {endpoint:?}"))?;
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .context("http client")?;
        let mut s = Self {
            http,
            base,
            bucket: bucket.to_string(),
            access: access.to_string(),
            secret: secret.to_string(),
            region: DEFAULT_REGION.to_string(),
        };
        // The location is asked in the default region, as minio-go does. A key that may see the
        // bucket but not its location (403) keeps the default region; the bucket's existence is
        // then checked with a HEAD, as the Go server does.
        let (status, body) = s
            .send(Method::GET, None, Some("location"), Vec::new(), None)
            .await?;
        if status.is_success() {
            s.region = location_region(&body);
        } else if status != StatusCode::FORBIDDEN && status != StatusCode::NOT_FOUND {
            bail!("bucket {bucket}: {}", describe(status, &body));
        }
        let (status, body) = s.send(Method::HEAD, None, None, Vec::new(), None).await?;
        match status {
            st if st.is_success() => {}
            StatusCode::NOT_FOUND => {
                let (st, body) = s.send(Method::PUT, None, None, Vec::new(), None).await?;
                if !st.is_success() {
                    bail!("make bucket {bucket}: {}", describe(st, &body));
                }
            }
            st => bail!("bucket {bucket}: {}", describe(st, &body)),
        }
        Ok(s)
    }

    pub async fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<()> {
        // minio-go sends application/octet-stream when no content type is given.
        let ct = if content_type.is_empty() {
            "application/octet-stream"
        } else {
            content_type
        };
        let (st, resp) = self
            .send(Method::PUT, Some(key), None, body.to_vec(), Some(ct))
            .await?;
        if !st.is_success() {
            bail!("put {key}: {}", describe(st, &resp));
        }
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let (st, body) = self
            .send(Method::GET, Some(key), None, Vec::new(), None)
            .await?;
        if !st.is_success() {
            bail!("get {key}: {}", describe(st, &body));
        }
        Ok(body)
    }

    /// Deleting what is not there is not an error (S3 answers 204 either way).
    pub async fn delete(&self, key: &str) -> Result<()> {
        let (st, body) = self
            .send(Method::DELETE, Some(key), None, Vec::new(), None)
            .await?;
        if !st.is_success() {
            bail!("delete {key}: {}", describe(st, &body));
        }
        Ok(())
    }

    /// One signed request to the bucket (or to one of its objects, with a query string).
    /// The URL is parsed once: the signature covers that URL and that Host, and reqwest
    /// sends exactly them.
    async fn send(
        &self,
        method: Method,
        key: Option<&str>,
        query: Option<&str>,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let mut raw = format!("{}/{}", self.base, self.bucket);
        if let Some(k) = key {
            check_key(k)?;
            raw.push('/');
            raw.push_str(&encode_key(k));
        }
        if let Some(q) = query {
            raw.push('?');
            raw.push_str(q);
        }
        let url = url::Url::parse(&raw).context("storage url")?;
        let host = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            (None, _) => bail!("storage endpoint has no host"),
        };

        let identity = Credentials::new(&self.access, &self.secret, None, None, "requara").into();
        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        let params: aws_sigv4::http_request::SigningParams = V4Params::builder()
            .identity(&identity)
            .region(&self.region)
            .name(SERVICE)
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .context("signing parameters")?
            .into();
        let headers = [("host", host.as_str())];
        let signable = SignableRequest::new(
            method.as_str(),
            url.as_str(),
            headers.into_iter(),
            SignableBody::Bytes(&body),
        )
        .context("signable request")?;
        let (instructions, _) = sign(signable, &params).context("sign")?.into_parts();

        let mut req = self.http.request(method, url);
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

/// The region in a GetBucketLocation answer. An empty constraint is us-east-1; the legacy
/// "EU" is eu-west-1, as minio-go maps it.
pub(crate) fn location_region(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let region = match (
        text.find("<LocationConstraint"),
        text.find("</LocationConstraint>"),
    ) {
        (Some(a), Some(b)) if a < b => text[a..b].rsplit('>').next().unwrap_or_default().trim(),
        _ => "",
    };
    match region {
        "" => DEFAULT_REGION.to_string(),
        "EU" => "eu-west-1".to_string(),
        other => other.to_string(),
    }
}

/// An S3 error for a log or an error text: the status and the error code from the XML body.
pub(crate) fn describe(status: StatusCode, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    match (text.find("<Code>"), text.find("</Code>")) {
        (Some(a), Some(b)) if a < b => format!("{status} {}", &text[a + 6..b]),
        _ => status.to_string(),
    }
}

/// A key with a "." or ".." segment cannot be sent: the URL parser would resolve it, so the
/// signed path and the sent path would differ. Keys this server writes never have one.
pub(crate) fn check_key(key: &str) -> Result<()> {
    if key.split('/').any(|seg| seg == "." || seg == "..") {
        bail!("object key {key:?} has a . or .. path segment, which S3 paths cannot carry here");
    }
    Ok(())
}

/// An object key as S3 wants it in the path: unreserved characters and / stay, the rest is
/// percent-encoded once.
pub(crate) fn encode_key(key: &str) -> String {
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
    async fn the_endpoint_may_name_its_scheme() {
        let (ep, _) = fake().await;
        S3::new(
            &format!("http://{ep}/"),
            "test-access",
            "test-secret",
            "requara",
            false,
        )
        .await
        .unwrap();
        // https:// asks for TLS, which this plain server can't answer.
        let tls = format!("https://{ep}");
        assert!(
            S3::new(&tls, "test-access", "test-secret", "requara", false)
                .await
                .is_err()
        );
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

#[cfg(test)]
mod key_and_region_tests {
    use super::*;

    #[test]
    fn dot_segments_are_refused_and_other_keys_pass() {
        assert!(check_key("a/../b").is_err());
        assert!(check_key("./x").is_err());
        assert!(check_key("history/7c1f9d0e").is_ok());
        assert!(check_key("history/a.b..c").is_ok());
    }

    #[test]
    fn location_answers_map_to_regions_as_minio_does() {
        assert_eq!(location_region(b""), "us-east-1");
        assert_eq!(
            location_region(br#"<?xml version="1.0"?><LocationConstraint xmlns="x">eu-west-1</LocationConstraint>"#),
            "eu-west-1"
        );
        assert_eq!(
            location_region(b"<LocationConstraint>EU</LocationConstraint>"),
            "eu-west-1"
        );
        assert_eq!(
            location_region(b"<LocationConstraint></LocationConstraint>"),
            "us-east-1"
        );
    }
}
