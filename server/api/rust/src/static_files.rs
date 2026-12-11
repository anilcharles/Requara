//! The web UI from REQUARA_STATIC_DIR, answered the way the Go server answers it
//! (internal/api/static.go, with net/http's FileServer and ServeFile): the same
//! status, content types, cache headers and redirects, the app shell for client
//! routes, and the precompressed core module for clients that take gzip.
//! dev/scripts/route_diff.py checks both servers against the same build.
//!
//! Not done: byte ranges (Go answers 206 to a Range header) and content sniffing
//! beyond text or binary for files whose extension has no known type.

use std::path::{Path, PathBuf};

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use chrono::{DateTime, NaiveDateTime, Utc};
use futures::Stream;
use percent_encoding::percent_decode_str;
use tokio::io::AsyncReadExt;

/// The layout of the HTTP date (RFC 1123, always GMT) that Last-Modified uses.
const HTTP_DATE: &str = "%a, %d %b %Y %H:%M:%S GMT";
const TEXT: &str = "text/plain; charset=utf-8";
const NOT_FOUND_BODY: &str = "404 page not found\n";
const IMMUTABLE: &str = "public, max-age=31536000, immutable"; // file names carry a content hash
const NO_CACHE: &str = "no-cache";
const PERMISSIONS_POLICY: HeaderName = HeaderName::from_static("permissions-policy");

/// Answers one request for the web UI in dir.
pub async fn serve(dir: &Path, req: Request) -> Response {
    let head = req.method() == Method::HEAD;
    if req.method() != Method::GET && !head {
        return text(StatusCode::NOT_FOUND, HeaderMap::new(), NOT_FOUND_BODY);
    }
    // Browser hardening for the app's pages.
    let mut h = HeaderMap::new();
    security_headers(&mut h);

    // The path is decoded before it is cleaned, as Go's r.URL.Path is.
    let raw = percent_decode_str(req.uri().path())
        .decode_utf8_lossy()
        .into_owned();
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let headers = req.headers();
    let ims = if headers.contains_key(header::IF_NONE_MATCH) {
        None // Go skips If-Modified-Since when If-None-Match is sent
    } else {
        headers
            .get(header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let ims = ims.as_deref();
    let gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("gzip");
    let p = clean(&raw);

    // The web workspace's WebAssembly module ships precompressed next to the original.
    if p.starts_with("/core/") && gzip {
        let mut gz = dir.join(rel(&p)).into_os_string();
        gz.push(".gz");
        let gz = PathBuf::from(gz);
        if let Some(meta) = stat_file(&gz).await {
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE));
            return file(&gz, &meta, h, head, ims, ext_type(&p)).await;
        }
    }

    if p != "/" {
        let path = dir.join(rel(&p));
        if let Some(meta) = stat_file(&path).await {
            let cache = if p.starts_with("/assets/") {
                IMMUTABLE
            } else {
                NO_CACHE
            };
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            // net/http's FileServer redirects these two spellings of a file.
            if raw.ends_with("/index.html") {
                return redirect(h, "./", &query);
            }
            if raw.ends_with('/') {
                return redirect(h, &format!("../{}", base(&raw)), &query);
            }
            return file(&path, &meta, h, head, ims, ext_type(&p)).await;
        }
        if p.starts_with("/assets/") {
            return text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY);
        }
    }

    // A client route: the app shell. ServeFile refuses a raw path with ".." in it.
    if contains_dotdot(&raw) {
        return text(StatusCode::BAD_REQUEST, h, "invalid URL path\n");
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE));
    let index = dir.join("index.html");
    match stat_file(&index).await {
        Some(meta) => file(&index, &meta, h, head, ims, ext_type(".html")).await,
        None => text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY),
    }
}

fn security_headers(h: &mut HeaderMap) {
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    h.insert(
        PERMISSIONS_POLICY,
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
}

/// http.Error: plain text, nosniff, and the body given.
fn text(status: StatusCode, mut h: HeaderMap, body: &'static str) -> Response {
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(TEXT));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    respond(status, h, Body::from(body))
}

/// A 301 to to (plus the query), as Go's localRedirect sends it.
fn redirect(mut h: HeaderMap, to: &str, query: &str) -> Response {
    let location = format!("{to}{query}");
    let value = HeaderValue::from_str(&location)
        .or_else(|_| HeaderValue::from_bytes(location.as_bytes()))
        .unwrap_or_else(|_| HeaderValue::from_static("./"));
    h.insert(header::LOCATION, value);
    respond(StatusCode::MOVED_PERMANENTLY, h, Body::empty())
}

fn respond(status: StatusCode, h: HeaderMap, body: Body) -> Response {
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    *resp.headers_mut() = h;
    resp
}

/// Sends a file the way FileServer does: Last-Modified, 304 for a current
/// If-Modified-Since, the content type from the extension or else from the
/// bytes, and the body (none for HEAD).
async fn file(
    path: &Path,
    meta: &std::fs::Metadata,
    mut h: HeaderMap,
    head: bool,
    ims: Option<&str>,
    ctype: Option<&'static str>,
) -> Response {
    if let Ok(modified) = meta.modified() {
        let secs = DateTime::<Utc>::from(modified).timestamp();
        if let Ok(v) = HeaderValue::from_str(
            &DateTime::<Utc>::from(modified)
                .format(HTTP_DATE)
                .to_string(),
        ) {
            h.insert(header::LAST_MODIFIED, v);
        }
        if let Some(since) = ims.and_then(parse_http_date)
            && secs <= since
        {
            return respond(StatusCode::NOT_MODIFIED, h, Body::empty());
        }
    }
    let ctype = match ctype {
        Some(t) => t.to_string(),
        None => sniff(path).await.to_string(),
    };
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&ctype).unwrap_or_else(|_| HeaderValue::from_static(TEXT)),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&meta.len().to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if head {
        return respond(StatusCode::OK, h, Body::empty());
    }
    match tokio::fs::File::open(path).await {
        Ok(f) => respond(StatusCode::OK, h, Body::from_stream(chunks(f))),
        Err(_) => text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY),
    }
}

fn chunks(f: tokio::fs::File) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> {
    futures::stream::unfold(f, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), f))
            }
            Err(e) => Some((Err(e), f)),
        }
    })
}

async fn stat_file(path: &Path) -> Option<std::fs::Metadata> {
    tokio::fs::metadata(path).await.ok().filter(|m| m.is_file())
}

/// net/http's sniffing, reduced to what the web build needs: a gzip stream,
/// else text when the first 512 bytes have no control bytes, else binary.
async fn sniff(path: &Path) -> &'static str {
    let mut head = Vec::with_capacity(512);
    if let Ok(f) = tokio::fs::File::open(path).await {
        let _ = f.take(512).read_to_end(&mut head).await;
    }
    if head.starts_with(&[0x1f, 0x8b, 0x08]) {
        return "application/x-gzip";
    }
    let binary = head
        .iter()
        .any(|b| matches!(b, 0..=8 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f));
    if binary {
        "application/octet-stream"
    } else {
        TEXT
    }
}

/// The content type mime.TypeByExtension gives for the builtin table, plus the
/// font, icon and text types of the usual system table. None: sniff the bytes.
fn ext_type(p: &str) -> Option<&'static str> {
    let name = p.rsplit('/').next().unwrap_or("");
    let ext = name.rfind('.').map(|i| name[i..].to_ascii_lowercase())?;
    Some(match ext.as_str() {
        ".avif" => "image/avif",
        ".css" => "text/css; charset=utf-8",
        ".gif" => "image/gif",
        ".htm" | ".html" => "text/html; charset=utf-8",
        ".ico" => "image/x-icon",
        ".jpeg" | ".jpg" => "image/jpeg",
        ".js" | ".mjs" => "text/javascript; charset=utf-8",
        ".json" => "application/json",
        ".otf" => "font/otf",
        ".pdf" => "application/pdf",
        ".png" => "image/png",
        ".svg" => "image/svg+xml",
        ".ttf" => "font/ttf",
        ".txt" => TEXT,
        ".wasm" => "application/wasm",
        ".webp" => "image/webp",
        ".woff" => "font/woff",
        ".woff2" => "font/woff2",
        ".xml" => "text/xml; charset=utf-8",
        _ => return None,
    })
}

/// path.Clean("/" + raw): dot segments resolved, empty ones dropped, no trailing slash.
fn clean(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let rooted = format!("/{raw}");
    for seg in rooted.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

/// The cleaned path without its leading slash, as a path under the build dir.
fn rel(p: &str) -> &str {
    p.trim_start_matches('/')
}

/// path.Base of a raw path with its trailing slashes removed.
fn base(raw: &str) -> &str {
    raw.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// net/http's containsDotDot: a path segment that is "..".
fn contains_dotdot(raw: &str) -> bool {
    raw.contains("..") && raw.split('/').any(|s| s == "..")
}

/// The date after its weekday, which Go's http.ParseTime does not check either.
fn parse_http_date(s: &str) -> Option<i64> {
    let (_, date) = s.split_once(", ")?;
    NaiveDateTime::parse_from_str(date, "%d %b %Y %H:%M:%S GMT")
        .ok()
        .map(|d| d.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::router_with;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    /// A build dir with the shapes of the real one: the shell, a hashed asset,
    /// an icon, the core module with and without its gzip copy, and a file in a
    /// directory that has the same name as a route.
    fn build() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let w = |name: &str, body: &[u8]| {
            let p = dir.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        w("index.html", b"<html>app</html>");
        w("assets/app-1a2b.js", b"console.log(1)");
        w("assets/index-9f.css", b"body{}");
        w("favicon.svg", b"<svg/>");
        w("core/requara-core.wasm", b"\0asm-raw");
        w("core/requara-core.wasm.gz", b"gz-bytes");
        w("core/worker.js", b"self.onmessage=1");
        dir
    }

    async fn get(
        dir: &tempfile::TempDir,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut b = HttpRequest::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        router_with(Some(dir.path().to_path_buf()))
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn body(resp: Response) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec()
    }

    fn header<'a>(resp: &'a Response, name: &str) -> Option<&'a str> {
        resp.headers().get(name).and_then(|v| v.to_str().ok())
    }

    #[test]
    fn paths_clean_like_go() {
        assert_eq!(clean("/a/../../b"), "/b");
        assert_eq!(clean("//a//b/"), "/a/b");
        assert_eq!(clean("/"), "/");
        assert_eq!(clean("/apis/../x"), "/x");
        assert_eq!(base("/favicon.svg/"), "favicon.svg");
        assert!(contains_dotdot("/apis/../x"));
        assert!(!contains_dotdot("/a..b/c"));
    }

    #[test]
    fn extensions_have_go_types() {
        assert_eq!(
            ext_type("/assets/a.js"),
            Some("text/javascript; charset=utf-8")
        );
        assert_eq!(ext_type("/core/x.wasm"), Some("application/wasm"));
        assert_eq!(ext_type("/x/A.WOFF2"), Some("font/woff2"));
        assert_eq!(ext_type("/x/noext"), None);
    }

    #[tokio::test]
    async fn the_shell_answers_the_root_and_client_routes() {
        let dir = build();
        for uri in ["/", "/apis/123", "/settings/keys", "/api/nope", "/assets/"] {
            let resp = get(&dir, "GET", uri, &[]).await;
            assert_eq!(resp.status(), StatusCode::OK, "{uri}");
            assert_eq!(
                header(&resp, "content-type"),
                Some("text/html; charset=utf-8"),
                "{uri}"
            );
            assert_eq!(header(&resp, "cache-control"), Some("no-cache"), "{uri}");
            assert_eq!(header(&resp, "x-frame-options"), Some("DENY"), "{uri}");
            assert_eq!(body(resp).await, b"<html>app</html>", "{uri}");
        }
    }

    #[tokio::test]
    async fn assets_are_immutable_and_a_missing_asset_is_a_plain_404() {
        let dir = build();
        let resp = get(&dir, "GET", "/assets/app-1a2b.js", &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, "cache-control"), Some(IMMUTABLE));
        assert_eq!(
            header(&resp, "content-type"),
            Some("text/javascript; charset=utf-8")
        );
        assert_eq!(body(resp).await, b"console.log(1)");

        let resp = get(&dir, "GET", "/assets/missing.js", &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(header(&resp, "cache-control").is_none());
        assert_eq!(body(resp).await, NOT_FOUND_BODY.as_bytes());
    }

    #[tokio::test]
    async fn files_keep_their_types_and_cache_headers() {
        let dir = build();
        let resp = get(&dir, "GET", "/favicon.svg", &[]).await;
        assert_eq!(header(&resp, "content-type"), Some("image/svg+xml"));
        assert_eq!(header(&resp, "cache-control"), Some("no-cache"));
        assert!(header(&resp, "last-modified").unwrap().ends_with(" GMT"));
        let resp = get(&dir, "GET", "/core/worker.js", &[]).await;
        assert_eq!(
            header(&resp, "content-type"),
            Some("text/javascript; charset=utf-8")
        );
    }

    #[tokio::test]
    async fn only_get_and_head_get_the_ui_other_methods_get_the_plain_404() {
        let dir = build();
        let resp = get(&dir, "POST", "/apis", &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&resp, "content-type"), Some(TEXT));
        assert_eq!(header(&resp, "x-content-type-options"), Some("nosniff"));
        assert!(header(&resp, "x-frame-options").is_none());

        let resp = get(&dir, "HEAD", "/", &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(body(resp).await.is_empty());
    }

    #[tokio::test]
    async fn index_and_trailing_slash_spellings_redirect_as_go_does() {
        let dir = build();
        let resp = get(&dir, "GET", "/index.html", &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(header(&resp, "location"), Some("./"));
        let resp = get(&dir, "GET", "/favicon.svg/", &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(header(&resp, "location"), Some("../favicon.svg"));
        let resp = get(&dir, "GET", "/index.html?x=1", &[]).await;
        assert_eq!(header(&resp, "location"), Some("./?x=1"));
    }

    #[tokio::test]
    async fn dot_dot_paths_are_refused_like_servefile() {
        let dir = build();
        for uri in ["/apis/../x", "/%2e%2e/x"] {
            let resp = get(&dir, "GET", uri, &[]).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
            assert!(header(&resp, "cache-control").is_none(), "{uri}");
            assert_eq!(body(resp).await, b"invalid URL path\n", "{uri}");
        }
    }

    #[tokio::test]
    async fn the_gzip_module_is_sent_to_clients_that_take_gzip() {
        let dir = build();
        let resp = get(
            &dir,
            "GET",
            "/core/requara-core.wasm",
            &[("accept-encoding", "br, gzip")],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, "content-encoding"), Some("gzip"));
        assert_eq!(header(&resp, "vary"), Some("Accept-Encoding"));
        assert_eq!(header(&resp, "content-type"), Some("application/wasm"));
        assert_eq!(header(&resp, "cache-control"), Some("no-cache"));
        assert_eq!(body(resp).await, b"gz-bytes");

        let resp = get(&dir, "GET", "/core/requara-core.wasm", &[]).await;
        assert!(header(&resp, "content-encoding").is_none());
        assert_eq!(body(resp).await, b"\0asm-raw");
    }

    #[tokio::test]
    async fn a_current_if_modified_since_is_304() {
        let dir = build();
        let resp = get(
            &dir,
            "GET",
            "/",
            &[("if-modified-since", "Sat, 01 Jan 2100 00:00:00 GMT")],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        assert!(header(&resp, "last-modified").is_some());
        assert!(header(&resp, "content-type").is_none());
        let resp = get(
            &dir,
            "GET",
            "/",
            &[("if-modified-since", "Thu, 01 Jan 1970 00:00:00 GMT")],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
