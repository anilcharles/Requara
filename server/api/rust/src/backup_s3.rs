//! The s3 backup method (internal/db/backup_s3.go): a pg_dump custom-format archive streamed to
//! S3-compatible object storage (AWS S3, SeaweedFS, R2) in 16 MB parts. Nothing is written to
//! disk (the root filesystem is read-only in Helm). The object is only completed once pg_dump
//! has succeeded; a failed dump or upload leaves no object behind.

use std::{process::Stdio, time::SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use aws_credential_types::Credentials;
use aws_sigv4::{
    http_request::{
        PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
        sign,
    },
    sign::v4::SigningParams as V4Params,
};
use futures::future::BoxFuture;
use reqwest::{Method, StatusCode};
use tokio::io::AsyncReadExt;

use crate::backup::{Saver, strip_password};
use crate::storage::{check_key, describe, encode_key, location_region};

/// Go's s3PartSize: bounds the memory an upload of unknown length uses.
pub const PART_SIZE: usize = 16 << 20;

/// Where the s3 backup goes. The keys come from OpenBao (secret/requara/<env>/backup); the rest
/// from REQUARA_BACKUP_S3_*.
#[derive(Clone, Default, PartialEq)]
pub struct S3Settings {
    /// URL, e.g. https://s3.eu-west-1.amazonaws.com or http://seaweedfs:8333; https:// when
    /// no scheme is given.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// Key prefix, e.g. "requara/".
    pub prefix: String,
    /// The bucket in the path, not the host name (SeaweedFS).
    pub path_style: bool,
    pub access_key: String,
    pub secret_key: String,
}

/// Never prints the keys.
impl std::fmt::Debug for S3Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Settings")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("path_style", &self.path_style)
            .finish_non_exhaustive()
    }
}

/// REQUARA_BACKUP_S3_*; the keys are filled in from OpenBao by config::load.
pub fn settings_from_env(getenv: impl Fn(&str) -> Option<String>) -> S3Settings {
    let get = |k: &str| getenv(k).unwrap_or_default().trim().to_string();
    S3Settings {
        endpoint: get("REQUARA_BACKUP_S3_ENDPOINT"),
        region: get("REQUARA_BACKUP_S3_REGION"),
        bucket: get("REQUARA_BACKUP_S3_BUCKET"),
        prefix: get("REQUARA_BACKUP_S3_PREFIX"),
        // Go's strconv.ParseBool; anything else is false.
        path_style: matches!(
            getenv("REQUARA_BACKUP_S3_PATH_STYLE").as_deref(),
            Some("1" | "t" | "T" | "true" | "TRUE" | "True")
        ),
        access_key: String::new(),
        secret_key: String::new(),
    }
}

pub struct S3Backup {
    pub settings: S3Settings,
    /// scheme://host[:port] of the endpoint.
    base: url::Url,
    /// The pg_dump binary.
    pub pg_dump: String,
}

/// Go's newS3Backup: refuses missing settings and an endpoint that is not scheme and host.
pub fn new(s: S3Settings) -> Result<S3Backup> {
    let mut missing = Vec::new();
    if s.endpoint.is_empty() {
        missing.push("REQUARA_BACKUP_S3_ENDPOINT");
    }
    if s.bucket.is_empty() {
        missing.push("REQUARA_BACKUP_S3_BUCKET");
    }
    if s.access_key.is_empty() || s.secret_key.is_empty() {
        missing.push("access_key and secret_key in the backup secret (OpenBao or Vault: secret/requara/<env>/backup)");
    }
    if !missing.is_empty() {
        bail!("the s3 backup method needs {}", missing.join(", "));
    }
    let base = endpoint_url(&s.endpoint)?;
    Ok(S3Backup {
        settings: s,
        base,
        pg_dump: "pg_dump".into(),
    })
}

/// Go's endpointURL: https:// when no scheme is given; a path is refused rather than dropped.
fn endpoint_url(endpoint: &str) -> Result<url::Url> {
    let ep = if endpoint.contains("://") {
        endpoint.to_string()
    } else {
        format!("https://{endpoint}")
    };
    let u = url::Url::parse(&ep)
        .ok()
        .filter(|u| u.host_str().is_some_and(|h| !h.is_empty()))
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .ok_or_else(|| anyhow!("REQUARA_BACKUP_S3_ENDPOINT {endpoint:?} is not an http(s) URL"))?;
    if !u.path().trim_matches('/').is_empty() || u.query().is_some() {
        bail!(
            "REQUARA_BACKUP_S3_ENDPOINT {endpoint:?} has a path; give only scheme and host \
             (put the bucket in REQUARA_BACKUP_S3_BUCKET and folders in REQUARA_BACKUP_S3_PREFIX)"
        );
    }
    Ok(u)
}

impl Saver for S3Backup {
    fn method(&self) -> &'static str {
        "s3"
    }

    fn save<'a>(
        &'a self,
        db_url: &'a str,
        source: &'a str,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(String, String)>> {
        Box::pin(async move {
            let s = &self.settings;
            let prefix = s.prefix.trim_matches('/');
            let key = if prefix.is_empty() {
                format!("{name}.dump")
            } else {
                format!("{prefix}/{name}.dump")
            };
            let place = format!("s3://{}/{key}", s.bucket);
            self.upload(db_url, source, &key)
                .await
                .map_err(|e| match e {
                    Failure::Dump(e) => e,
                    Failure::Upload(e) => anyhow!("upload backup to {place}: {e:#}"),
                })?;
            let restore = format!(
                "stop the server, download {place} (e.g. aws s3 cp --endpoint-url {} {place} backup.dump), \
                 then restore with: pg_restore --clean --if-exists --no-owner -d <database url> backup.dump; \
                 then start the previous image (e.g. :latest)",
                s.endpoint
            );
            Ok((place, restore))
        })
    }
}

/// Which side failed: pg_dump's error is the cause and is reported as it is.
enum Failure {
    Dump(anyhow::Error),
    Upload(anyhow::Error),
}

impl S3Backup {
    async fn upload(&self, db_url: &str, source: &str, key: &str) -> Result<(), Failure> {
        let (url, password) = strip_password(db_url).map_err(Failure::Dump)?;
        let mut cmd = tokio::process::Command::new(&self.pg_dump);
        cmd.args(["--format=custom", "--no-owner"])
            .arg(format!("--dbname={url}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(p) = password {
            cmd.env("PGPASSWORD", p); // the password stays out of the command line
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("pg_dump {source}"))
            .map_err(Failure::Dump)?;
        let mut out = child.stdout.take().expect("piped stdout");
        let mut err = child.stderr.take().expect("piped stderr");
        let stderr = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf).await;
            buf
        });

        let client = Client::new(self).await.map_err(Failure::Upload)?;
        let first = read_part(&mut out)
            .await
            .map_err(|e| Failure::Dump(anyhow!("pg_dump {source}: read its output: {e}")))?;
        if first.len() < PART_SIZE {
            // All of it fits in one part: one PUT, once pg_dump has succeeded.
            if let Some(e) = dump_failed(&mut child, stderr, source).await {
                return Err(Failure::Dump(e));
            }
            return client.put(key, first).await.map_err(Failure::Upload);
        }
        let upload = client.initiate(key).await.map_err(Failure::Upload)?;
        let mut etags = Vec::new();
        let mut part = first;
        let result: Result<(), Failure> = async {
            loop {
                let n = etags.len() + 1;
                etags.push(
                    client
                        .put_part(key, &upload, n, part)
                        .await
                        .map_err(Failure::Upload)?,
                );
                part = read_part(&mut out).await.map_err(|e| {
                    Failure::Dump(anyhow!("pg_dump {source}: read its output: {e}"))
                })?;
                if part.is_empty() {
                    break;
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            let _ = child.start_kill(); // the upload failed: stop pg_dump
            let _ = child.wait().await;
            client.abort(key, &upload).await;
            return Err(e);
        }
        if let Some(e) = dump_failed(&mut child, stderr, source).await {
            client.abort(key, &upload).await;
            return Err(Failure::Dump(e));
        }
        if let Err(e) = client.complete(key, &upload, &etags).await {
            client.abort(key, &upload).await;
            return Err(Failure::Upload(e));
        }
        Ok(())
    }
}

/// pg_dump's failure once it has ended, with what it wrote to stderr; None when it succeeded.
async fn dump_failed(
    child: &mut tokio::process::Child,
    stderr: tokio::task::JoinHandle<Vec<u8>>,
    source: &str,
) -> Option<anyhow::Error> {
    let status = child.wait().await;
    let text = stderr.await.unwrap_or_default();
    match status {
        Ok(st) if st.success() => None,
        Ok(st) => Some(anyhow!(
            "pg_dump {source}: {st}: {}",
            String::from_utf8_lossy(&text).trim()
        )),
        Err(e) => Some(anyhow!("pg_dump {source}: {e}")),
    }
}

/// Up to PART_SIZE bytes; fewer only at the end of the output.
async fn read_part(r: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(PART_SIZE);
    let mut limited = r.take(PART_SIZE as u64);
    limited.read_to_end(&mut buf).await?;
    Ok(buf)
}

/// Signed requests to one bucket, path-style or virtual-host style as minio-go sends them.
struct Client<'a> {
    b: &'a S3Backup,
    http: reqwest::Client,
    region: String,
}

impl<'a> Client<'a> {
    /// With REQUARA_BACKUP_S3_REGION empty, the bucket's region is asked first, as minio-go does;
    /// an answer that does not say keeps us-east-1.
    async fn new(b: &'a S3Backup) -> Result<Client<'a>> {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .build()
            .context("http client")?;
        let mut c = Client {
            b,
            http,
            region: if b.settings.region.is_empty() {
                "us-east-1".into()
            } else {
                b.settings.region.clone()
            },
        };
        if b.settings.region.is_empty() {
            c.region = c.bucket_region().await.context("bucket location")?;
        }
        Ok(c)
    }

    /// minio-go's processBucketLocationResponse: the bucket's region from ?location. A refusal
    /// that names a region (AccessDenied, InvalidRegion, AuthorizationHeaderMalformed, as
    /// x-amz-bucket-region or <Region>) gives that region, else us-east-1; a backup key without
    /// s3:GetBucketLocation still works that way. Any other error fails the backup.
    async fn bucket_region(&self) -> Result<String> {
        let url = self.url(None, "location")?;
        let res = self.request(Method::GET, url, Vec::new()).await?;
        let st = res.status();
        let header_region = res
            .headers()
            .get("x-amz-bucket-region")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_string());
        let server = res
            .headers()
            .get(reqwest::header::SERVER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = res.bytes().await.context("storage response")?;
        if st == StatusCode::OK {
            return Ok(location_region(&body));
        }
        let code = xml_value(&body, "Code").unwrap_or_else(|| match st {
            StatusCode::FORBIDDEN => "AccessDenied".into(),
            _ => String::new(),
        });
        let region = xml_value(&body, "Region")
            .filter(|r| !r.is_empty())
            .or(header_region)
            .filter(|r| !r.is_empty());
        match code.as_str() {
            "NotImplemented" if server == "AmazonSnowball" => Ok("snowball".into()),
            "NotImplemented" if server == "cloudflare" => Ok("us-east-1".into()),
            "AuthorizationHeaderMalformed" | "InvalidRegion" | "AccessDenied" => {
                Ok(region.unwrap_or_else(|| "us-east-1".into()))
            }
            _ => bail!("{}", describe(st, &body)),
        }
    }

    async fn put(&self, key: &str, body: Vec<u8>) -> Result<()> {
        let (st, resp) = self.send(Method::PUT, Some(key), "", body).await?;
        if !st.is_success() {
            bail!("{}", describe(st, &resp));
        }
        Ok(())
    }

    async fn initiate(&self, key: &str) -> Result<String> {
        let (st, resp) = self
            .send(Method::POST, Some(key), "uploads=", Vec::new())
            .await?;
        if !st.is_success() {
            bail!("{}", describe(st, &resp));
        }
        xml_value(&resp, "UploadId").ok_or_else(|| anyhow!("no UploadId in the answer"))
    }

    async fn put_part(&self, key: &str, upload: &str, n: usize, body: Vec<u8>) -> Result<String> {
        let query = format!("partNumber={n}&uploadId={}", enc(upload));
        let url = self.url(Some(key), &query)?;
        let res = self.request(Method::PUT, url, body).await?;
        let st = res.status();
        let etag = res
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let resp = res.bytes().await.context("storage response")?;
        if !st.is_success() {
            bail!("part {n}: {}", describe(st, &resp));
        }
        etag.ok_or_else(|| anyhow!("part {n}: no ETag in the answer"))
    }

    async fn complete(&self, key: &str, upload: &str, etags: &[String]) -> Result<()> {
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (i, e) in etags.iter().enumerate() {
            xml.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
                i + 1,
                xml_escape(e)
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let query = format!("uploadId={}", enc(upload));
        let (st, resp) = self
            .send(Method::POST, Some(key), &query, xml.into_bytes())
            .await?;
        // S3 may answer 200 with an error in the body.
        if !st.is_success() || String::from_utf8_lossy(&resp).contains("<Error>") {
            bail!("complete: {}", describe(st, &resp));
        }
        Ok(())
    }

    /// Drops the parts sent so far; a failure here only leaves parts S3 expires by its rules.
    async fn abort(&self, key: &str, upload: &str) {
        let query = format!("uploadId={}", enc(upload));
        if let Err(e) = self
            .send(Method::DELETE, Some(key), &query, Vec::new())
            .await
        {
            tracing::warn!(err = %format!("{e:#}"), "s3 backup: abort the upload");
        }
    }

    fn url(&self, key: Option<&str>, query: &str) -> Result<url::Url> {
        let s = &self.b.settings;
        let base = &self.b.base;
        let host = match base.port() {
            Some(p) => format!("{}:{p}", base.host_str().unwrap_or_default()),
            None => base.host_str().unwrap_or_default().to_string(),
        };
        let mut raw = if s.path_style {
            format!("{}://{host}/{}", base.scheme(), s.bucket)
        } else {
            format!("{}://{}.{host}", base.scheme(), s.bucket)
        };
        match key {
            Some(k) => {
                check_key(k)?;
                raw.push('/');
                raw.push_str(&encode_key(k));
            }
            None if !s.path_style => raw.push('/'),
            None => {}
        }
        if !query.is_empty() {
            raw.push('?');
            raw.push_str(query);
        }
        url::Url::parse(&raw).context("backup url")
    }

    async fn send(
        &self,
        method: Method,
        key: Option<&str>,
        query: &str,
        body: Vec<u8>,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let url = self.url(key, query)?;
        let res = self.request(method, url, body).await?;
        let st = res.status();
        let bytes = res.bytes().await.context("storage response")?.to_vec();
        Ok((st, bytes))
    }

    /// One request, signed with SigV4 over exactly the URL and Host sent.
    async fn request(
        &self,
        method: Method,
        url: url::Url,
        body: Vec<u8>,
    ) -> Result<reqwest::Response> {
        let s = &self.b.settings;
        let host = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            (None, _) => bail!("backup endpoint has no host"),
        };
        let identity = Credentials::new(&s.access_key, &s.secret_key, None, None, "requara").into();
        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        let params: aws_sigv4::http_request::SigningParams = V4Params::builder()
            .identity(&identity)
            .region(&self.region)
            .name("s3")
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .context("signing parameters")?
            .into();
        let mut headers = vec![("host", host.as_str())];
        let is_object_put =
            method == Method::PUT && !url.query().is_some_and(|q| q.contains("partNumber"));
        if is_object_put {
            headers.push(("content-type", "application/octet-stream"));
        }
        let signable = SignableRequest::new(
            method.as_str(),
            url.as_str(),
            headers.iter().copied(),
            SignableBody::Bytes(&body),
        )
        .context("signable request")?;
        let (instructions, _) = sign(signable, &params).context("sign")?.into_parts();
        let mut req = self.http.request(method, url);
        for (name, value) in instructions.headers() {
            req = req.header(name, value);
        }
        if is_object_put {
            req = req.header(reqwest::header::CONTENT_TYPE, "application/octet-stream");
        }
        req.body(body).send().await.context("storage request")
    }
}

/// The text of the first <name> element.
fn xml_value(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim().to_string())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::{
        Router,
        body::Bytes,
        extract::{Request, State},
        http::{HeaderMap, StatusCode as Status},
        response::{IntoResponse, Response},
    };

    #[derive(Default)]
    struct Fake {
        objects: HashMap<String, Vec<u8>>,
        parts: HashMap<String, Vec<u8>>,
        fail: bool,
        aborts: usize,
        signed: bool,
    }
    type Shared = Arc<Mutex<Fake>>;

    async fn serve(State(f): State<Shared>, req: Request) -> Response {
        let (parts, body) = req.into_parts();
        let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let mut f = f.lock().unwrap();
        f.signed |= signed(&parts.headers);
        if f.fail {
            return (
                Status::INTERNAL_SERVER_ERROR,
                "<Error><Code>InternalError</Code><Message>disk full</Message></Error>",
            )
                .into_response();
        }
        let q = parts.uri.query().unwrap_or("");
        let has = |k: &str| {
            q.split('&')
                .any(|p| p == k || p.starts_with(&format!("{k}=")))
        };
        let path = parts.uri.path().to_string();
        let m = parts.method.as_str();
        match () {
            _ if m == "POST" && has("uploads") => "<InitiateMultipartUploadResult><Bucket>b</Bucket><Key>k</Key><UploadId>u1</UploadId></InitiateMultipartUploadResult>".into_response(),
            _ if m == "PUT" && has("partNumber") => {
                f.parts.entry(path).or_default().extend_from_slice(&body);
                ([("etag", "\"p\"")], "").into_response()
            }
            _ if m == "POST" && has("uploadId") => {
                assert!(String::from_utf8_lossy(&body).contains("<PartNumber>2</PartNumber>"));
                let data = f.parts.remove(&path).unwrap_or_default();
                f.objects.insert(path, data);
                "<CompleteMultipartUploadResult><ETag>\"x\"</ETag></CompleteMultipartUploadResult>".into_response()
            }
            _ if m == "DELETE" && has("uploadId") => {
                f.aborts += 1;
                f.parts.remove(&path);
                Status::NO_CONTENT.into_response()
            }
            _ if m == "PUT" => {
                f.objects.insert(path, body.to_vec());
                ([("etag", "\"x\"")], "").into_response()
            }
            _ => (Status::BAD_REQUEST, format!("unexpected {m} {}", parts.uri)).into_response(),
        }
    }

    fn signed(h: &HeaderMap) -> bool {
        h.get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("AWS4-HMAC-SHA256 Credential=ak/"))
    }

    async fn fake(fail: bool) -> (String, Shared) {
        let shared: Shared = Arc::new(Mutex::new(Fake {
            fail,
            ..Default::default()
        }));
        let app = Router::new().fallback(serve).with_state(shared.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), shared)
    }

    /// A pg_dump stand-in: the script's body runs with the arguments in "$@".
    fn pg_dump(dir: &tempfile::TempDir, script: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.path().join("pg_dump");
        std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin.display().to_string()
    }

    fn backup(endpoint: &str, bin: String) -> S3Backup {
        let mut b = new(S3Settings {
            endpoint: endpoint.into(),
            region: "us-east-1".into(),
            bucket: "backups".into(),
            prefix: "/requara/".into(),
            path_style: true,
            access_key: "ak".into(),
            secret_key: "sk".into(),
        })
        .unwrap();
        b.pg_dump = bin;
        b
    }

    #[tokio::test]
    async fn the_dump_is_streamed_to_the_bucket() {
        let (ep, f) = fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let b = backup(
            &ep,
            pg_dump(&dir, r#"printf 'PGDMP %s\n' "$*" "pw=$PGPASSWORD""#),
        );
        let (place, restore) = b
            .save(
                "postgres://u:secret@h/app",
                "app",
                "app_backup_v5_20261206100000",
            )
            .await
            .unwrap();
        assert_eq!(
            place,
            "s3://backups/requara/app_backup_v5_20261206100000.dump"
        );
        assert!(restore.contains(&format!("aws s3 cp --endpoint-url {ep} {place}")));
        let f = f.lock().unwrap();
        assert!(f.signed, "requests are signed");
        let got = String::from_utf8_lossy(
            &f.objects["/backups/requara/app_backup_v5_20261206100000.dump"],
        )
        .into_owned();
        assert!(
            got.contains("PGDMP --format=custom --no-owner --dbname=postgres://u@h/app"),
            "{got}"
        );
        assert!(
            !got.contains("secret@"),
            "the password is on pg_dump's command line"
        );
        assert!(got.contains("pw=secret"), "PGPASSWORD not passed: {got}");
    }

    #[tokio::test]
    async fn a_dump_over_one_part_is_a_multipart_upload() {
        let (ep, f) = fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let b = backup(&ep, pg_dump(&dir, "head -c 18874368 /dev/zero")); // 18 MiB
        b.save("postgres://u@h/app", "app", "app_b").await.unwrap();
        let f = f.lock().unwrap();
        assert_eq!(f.objects["/backups/requara/app_b.dump"].len(), 18 << 20);
        assert_eq!(f.aborts, 0);
    }

    #[tokio::test]
    async fn a_failed_upload_or_dump_leaves_no_object() {
        let dir = tempfile::tempdir().unwrap();
        let (ep, f) = fake(true).await;
        let b = backup(&ep, pg_dump(&dir, "printf PGDMP"));
        let e = b
            .save("postgres://u@h/app", "app", "app_b")
            .await
            .unwrap_err();
        assert!(
            format!("{e:#}").starts_with("upload backup to s3://backups/requara/app_b.dump: 500"),
            "{e:#}"
        );
        assert!(f.lock().unwrap().objects.is_empty());

        let (ep, f) = fake(false).await;
        let b = backup(&ep, pg_dump(&dir, "echo 'connection refused' >&2; exit 1"));
        let e = b
            .save("postgres://u@h/app", "app", "app_b")
            .await
            .unwrap_err();
        assert!(
            format!("{e:#}").starts_with("pg_dump app: exit status: 1: connection refused"),
            "{e:#}"
        );
        assert!(f.lock().unwrap().objects.is_empty());
    }

    /// A pg_dump that fails after more than one part was sent aborts the multipart upload.
    #[tokio::test]
    async fn a_dump_failing_midway_aborts_the_upload() {
        let (ep, f) = fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let b = backup(
            &ep,
            pg_dump(
                &dir,
                "head -c 18874368 /dev/zero\necho 'connection lost' >&2; exit 1",
            ),
        );
        let e = b
            .save("postgres://u:pw@h/app", "app", "app_b")
            .await
            .unwrap_err();
        assert!(format!("{e:#}").contains("connection lost"), "{e:#}");
        let f = f.lock().unwrap();
        assert_eq!(f.aborts, 1);
        assert!(f.objects.is_empty() && f.parts.is_empty());
    }

    /// A server answering ?location with status, the x-amz-bucket-region header and body.
    async fn location_fake(status: u16, region: &'static str, body: &'static str) -> String {
        let app = Router::new().fallback(move || async move {
            let mut res = (Status::from_u16(status).unwrap(), body).into_response();
            if !region.is_empty() {
                res.headers_mut()
                    .insert("x-amz-bucket-region", region.parse().unwrap());
            }
            res
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_region_is_found_as_minio_finds_it() {
        let region = |ep: String| async move {
            let mut b = backup(&ep, "pg_dump".into());
            b.settings.region = String::new();
            Client::new(&b)
                .await
                .map(|c| c.region)
                .map_err(|e| format!("{e:#}"))
        };
        let denied = "<Error><Code>AccessDenied</Code><Message>no</Message></Error>";
        // A key without s3:GetBucketLocation: AWS names the region in a header.
        assert_eq!(
            region(location_fake(403, "eu-west-1", denied).await)
                .await
                .unwrap(),
            "eu-west-1"
        );
        assert_eq!(
            region(location_fake(403, "", denied).await).await.unwrap(),
            "us-east-1"
        );
        let in_body =
            "<Error><Code>AuthorizationHeaderMalformed</Code><Region>ap-south-1</Region></Error>";
        assert_eq!(
            region(location_fake(400, "", in_body).await).await.unwrap(),
            "ap-south-1"
        );
        let ok = "<LocationConstraint>EU</LocationConstraint>";
        assert_eq!(
            region(location_fake(200, "", ok).await).await.unwrap(),
            "eu-west-1"
        );
        // Any other refusal stops the backup.
        let missing = "<Error><Code>NoSuchBucket</Code></Error>";
        let e = region(location_fake(404, "", missing).await)
            .await
            .unwrap_err();
        assert!(e.contains("NoSuchBucket"), "{e}");
    }

    #[test]
    fn missing_settings_are_named() {
        let e = new(S3Settings::default()).err().unwrap().to_string();
        assert!(e.contains("REQUARA_BACKUP_S3_ENDPOINT"), "{e}");
        assert!(e.contains("REQUARA_BACKUP_S3_BUCKET"), "{e}");
        assert!(e.contains("OpenBao"), "{e}");
    }

    #[test]
    fn an_endpoint_with_a_path_is_refused() {
        let with = |ep: &str| {
            new(S3Settings {
                endpoint: ep.into(),
                bucket: "b".into(),
                access_key: "a".into(),
                secret_key: "s".into(),
                ..Default::default()
            })
        };
        for ep in [
            "https://s3.example.com/backups",
            "http://seaweedfs:8333/a/b",
            "ftp://host",
        ] {
            assert!(with(ep).is_err(), "{ep}");
        }
        for ep in [
            "https://s3.example.com",
            "https://s3.example.com/",
            "seaweedfs:8333",
        ] {
            assert!(with(ep).is_ok(), "{ep}");
        }
    }

    #[tokio::test]
    async fn virtual_host_style_puts_the_bucket_in_the_host() {
        let mut b = backup("https://s3.example.com", "pg_dump".into());
        b.settings.path_style = false;
        let c = Client::new(&b).await.unwrap();
        assert_eq!(
            c.url(Some("requara/a.dump"), "").unwrap().as_str(),
            "https://backups.s3.example.com/requara/a.dump"
        );
        b.settings.path_style = true;
        let c = Client::new(&b).await.unwrap();
        assert_eq!(
            c.url(Some("a b.dump"), "uploads=").unwrap().as_str(),
            "https://s3.example.com/backups/a%20b.dump?uploads="
        );
    }

    #[test]
    fn settings_come_from_the_environment() {
        let env: HashMap<&str, &str> = [
            ("REQUARA_BACKUP_S3_ENDPOINT", " http://seaweedfs:8333 "),
            ("REQUARA_BACKUP_S3_BUCKET", "b"),
            ("REQUARA_BACKUP_S3_PATH_STYLE", "true"),
        ]
        .into();
        let s = settings_from_env(|k| env.get(k).map(|v| v.to_string()));
        assert_eq!(s.endpoint, "http://seaweedfs:8333");
        assert!(s.path_style);
        assert!(!format!("{s:?}").contains("secret"));
    }
}
