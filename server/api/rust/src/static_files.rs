//! The web UI from REQUARA_STATIC_DIR, answered the way the Go server answers it
//! (internal/api/static.go, with net/http's FileServer and ServeFile): the same
//! status, content types, cache and range headers, redirects, 304s and error
//! bodies, the app shell for client routes, and the precompressed core module
//! for clients that take gzip. dev/scripts/route_diff.py checks both servers
//! against the same build.
//!
//! Content types come from Go's builtin table (the shipped image has no system
//! mime table), else from the first bytes as net/http sniffs them: the font,
//! icon and gzip signatures, and text or binary. Not copied: the sniffing of
//! HTML, XML, images and video. Ranges: one range is answered with 206; several
//! ranges get the whole file (Go answers multipart).

use std::io::SeekFrom;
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
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};

/// The layout of the HTTP date (RFC 1123, always GMT) that Last-Modified uses.
const HTTP_DATE: &str = "%a, %d %b %Y %H:%M:%S GMT";
const TEXT: &str = "text/plain; charset=utf-8";
const NOT_FOUND_BODY: &str = "404 page not found\n";
const IMMUTABLE: &str = "public, max-age=31536000, immutable"; // file names carry a content hash
const NO_CACHE: &str = "no-cache";
const PERMISSIONS_POLICY: HeaderName = HeaderName::from_static("permissions-policy");

/// What the request asks for, read once.
struct Req {
    raw: String,   // the decoded path, as Go's r.URL.Path
    query: String, // with its "?", or empty
    head: bool,
    ims: Option<String>,
    range: Option<String>,
    if_range: Option<String>,
}

/// Answers one request for the web UI in dir.
pub async fn serve(dir: &Path, req: Request) -> Response {
    let head = req.method() == Method::HEAD;
    if req.method() != Method::GET && !head {
        return text(StatusCode::NOT_FOUND, HeaderMap::new(), NOT_FOUND_BODY);
    }
    // Browser hardening for the app's pages.
    let mut h = HeaderMap::new();
    security_headers(&mut h);

    let headers = req.headers();
    let ims = if headers.contains_key(header::IF_NONE_MATCH) {
        None // Go skips If-Modified-Since when If-None-Match is sent
    } else {
        header_str(headers, &header::IF_MODIFIED_SINCE)
    };
    let r = Req {
        // The path is decoded before it is cleaned, as Go's r.URL.Path is.
        raw: percent_decode_str(req.uri().path())
            .decode_utf8_lossy()
            .into_owned(),
        query: req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default(),
        head,
        ims,
        range: header_str(headers, &header::RANGE),
        if_range: header_str(headers, &header::IF_RANGE),
    };
    let gzip = header_str(headers, &header::ACCEPT_ENCODING).is_some_and(|v| v.contains("gzip"));
    let p = clean(&r.raw);

    // The web workspace's WebAssembly module ships precompressed next to the original.
    if p.starts_with("/core/") && gzip {
        let mut gz = dir.join(rel(&p)).into_os_string();
        gz.push(".gz");
        let gz = PathBuf::from(gz);
        if let Some(meta) = stat_file(&gz).await {
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE));
            return served(&gz, &meta, h, &r, ext_type(&p), true).await;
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
            if r.raw.ends_with("/index.html") {
                return redirect(h, "./", &r.query);
            }
            if r.raw.ends_with('/') {
                return redirect(h, &format!("../{}", base(&r.raw)), &r.query);
            }
            return file(&path, &meta, h, &r, ext_type(&p), false).await;
        }
        if p.starts_with("/assets/") {
            return text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY);
        }
    }

    // A client route: the app shell, through ServeFile (which refuses ".." and
    // redirects a raw /index.html).
    if contains_dotdot(&r.raw) {
        return refuse(h);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE));
    let index = dir.join("index.html");
    match stat_file(&index).await {
        Some(meta) => served(&index, &meta, h, &r, ext_type(".html"), false).await,
        None => text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY),
    }
}

fn header_str(h: &HeaderMap, name: &HeaderName) -> Option<String> {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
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

/// An error from a file's response: net/http's Error drops the file's headers
/// (range, encoding, cache and modification time, length) and keeps Vary and
/// Content-Range.
fn error(status: StatusCode, mut h: HeaderMap, body: &'static str) -> Response {
    for name in [
        header::ACCEPT_RANGES,
        header::CACHE_CONTROL,
        header::CONTENT_ENCODING,
        header::LAST_MODIFIED,
        header::CONTENT_LENGTH,
    ] {
        h.remove(name);
    }
    text(status, h, body)
}

/// ServeFile refuses a raw path with ".." in it.
fn refuse(h: HeaderMap) -> Response {
    error(StatusCode::BAD_REQUEST, h, "invalid URL path\n")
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

/// ServeFile's checks, then the file: the ones FileServer does not make (the
/// ".." refusal, and the /index.html redirect, which both make).
async fn served(
    path: &Path,
    meta: &std::fs::Metadata,
    h: HeaderMap,
    r: &Req,
    ctype: Option<&'static str>,
    encoded: bool,
) -> Response {
    if contains_dotdot(&r.raw) {
        return refuse(h);
    }
    if r.raw.ends_with("/index.html") {
        return redirect(h, "./", &r.query);
    }
    file(path, meta, h, r, ctype, encoded).await
}

/// Sends a file the way serveContent does: Last-Modified, 304 for a current
/// If-Modified-Since, a single range as 206 (or 416), the content type from the
/// extension or else from the bytes, and the body (none for HEAD).
async fn file(
    path: &Path,
    meta: &std::fs::Metadata,
    mut h: HeaderMap,
    r: &Req,
    ctype: Option<&'static str>,
    encoded: bool,
) -> Response {
    let size = meta.len();
    let modified = meta
        .modified()
        .ok()
        .map(|m| DateTime::<Utc>::from(m).timestamp());
    if let Some(secs) = modified
        && let Ok(v) = HeaderValue::from_str(
            &DateTime::<Utc>::from_timestamp(secs, 0)
                .unwrap_or_default()
                .format(HTTP_DATE)
                .to_string(),
        )
    {
        h.insert(header::LAST_MODIFIED, v);
    }
    if let Some(secs) = modified
        && let Some(since) = r.ims.as_deref().and_then(parse_http_date)
        && secs <= since
    {
        return respond(StatusCode::NOT_MODIFIED, h, Body::empty());
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let ctype = match ctype {
        Some(t) => t.to_string(),
        None => sniff(path).await.to_string(),
    };
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&ctype).unwrap_or_else(|_| HeaderValue::from_static(TEXT)),
    );

    if let Some(range) = r.range.as_deref()
        && if_range_matches(r.if_range.as_deref(), modified)
    {
        match parse_range(range, size) {
            Err(RangeErr::Invalid) => {
                return error(StatusCode::RANGE_NOT_SATISFIABLE, h, "invalid range\n");
            }
            Err(RangeErr::NoOverlap) => {
                h.insert(
                    header::CONTENT_RANGE,
                    header_value(&format!("bytes */{size}")),
                );
                return error(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    h,
                    "invalid range: failed to overlap\n",
                );
            }
            // One range is a partial response; several ranges get the whole file.
            Ok(ranges) if ranges.len() == 1 => {
                let (start, len) = ranges[0];
                return partial(path, h, r.head, (start, len), size).await;
            }
            Ok(_) => {}
        }
    }

    // Go leaves Content-Length out of an encoded file, but net/http adds it to
    // a response that fits in its first 2 KiB buffer, so small ones keep it.
    if !encoded || size < 2048 {
        h.insert(header::CONTENT_LENGTH, header_value(&size.to_string()));
    }
    if r.head {
        return respond(StatusCode::OK, h, Body::empty());
    }
    match tokio::fs::File::open(path).await {
        Ok(f) => respond(StatusCode::OK, h, Body::from_stream(chunks(f))),
        Err(_) => text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY),
    }
}

/// The 206 for one range of the file.
async fn partial(
    path: &Path,
    mut h: HeaderMap,
    head: bool,
    (start, len): (u64, u64),
    size: u64,
) -> Response {
    h.insert(
        header::CONTENT_RANGE,
        header_value(&format!("bytes {start}-{}/{size}", start + len - 1)),
    );
    h.insert(header::CONTENT_LENGTH, header_value(&len.to_string()));
    if head {
        return respond(StatusCode::PARTIAL_CONTENT, h, Body::empty());
    }
    let Ok(mut f) = tokio::fs::File::open(path).await else {
        return text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY);
    };
    if f.seek(SeekFrom::Start(start)).await.is_err() {
        return text(StatusCode::NOT_FOUND, h, NOT_FOUND_BODY);
    }
    respond(
        StatusCode::PARTIAL_CONTENT,
        h,
        Body::from_stream(chunks(f.take(len))),
    )
}

fn header_value(s: &str) -> HeaderValue {
    HeaderValue::from_str(s).unwrap_or_else(|_| HeaderValue::from_static("0"))
}

/// If-Range: absent, or a date equal to the file's modification time. An ETag
/// (the file has none) or any other value does not match.
fn if_range_matches(v: Option<&str>, modified: Option<i64>) -> bool {
    match v {
        None => true,
        Some(v) => matches!((parse_http_date(v), modified), (Some(t), Some(m)) if t == m),
    }
}

#[derive(Debug, PartialEq)]
enum RangeErr {
    Invalid,
    NoOverlap,
}

/// net/http's parseRange: the byte ranges as (start, length), or the error
/// that makes it a 416. A range that starts past the end is skipped; if none is
/// left, it is no overlap.
fn parse_range(s: &str, size: u64) -> Result<Vec<(u64, u64)>, RangeErr> {
    let Some(spec) = s.strip_prefix("bytes=") else {
        return Err(RangeErr::Invalid);
    };
    let mut out = Vec::new();
    let mut no_overlap = false;
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((start, end)) = part.split_once('-') else {
            return Err(RangeErr::Invalid);
        };
        let (start, end) = (start.trim(), end.trim());
        if start.is_empty() {
            // A suffix: the last n bytes. Zero bytes is no overlap (RFC 7233).
            if end.is_empty() || end.starts_with('-') {
                return Err(RangeErr::Invalid);
            }
            let n: u64 = end.parse().map_err(|_| RangeErr::Invalid)?;
            if n == 0 {
                no_overlap = true;
                continue;
            }
            let n = n.min(size);
            out.push((size - n, n));
        } else {
            let from: u64 = start.parse().map_err(|_| RangeErr::Invalid)?;
            if from >= size {
                no_overlap = true;
                continue;
            }
            let len = if end.is_empty() {
                size - from
            } else {
                let to: u64 = end.parse().map_err(|_| RangeErr::Invalid)?;
                if to < from {
                    return Err(RangeErr::Invalid);
                }
                to.min(size - 1) - from + 1
            };
            out.push((from, len));
        }
    }
    if no_overlap && out.is_empty() {
        return Err(RangeErr::NoOverlap);
    }
    Ok(out)
}

fn chunks<R: AsyncRead + Unpin>(r: R) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> {
    futures::stream::unfold(r, |mut r| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    })
}

async fn stat_file(path: &Path) -> Option<std::fs::Metadata> {
    tokio::fs::metadata(path).await.ok().filter(|m| m.is_file())
}

/// net/http's sniffing for the signatures the web build can have without an
/// extension in Go's table: fonts, icons and gzip. Then text, or binary when the
/// first 512 bytes have a control byte.
async fn sniff(path: &Path) -> &'static str {
    let mut head = Vec::with_capacity(512);
    if let Ok(f) = tokio::fs::File::open(path).await {
        let _ = f.take(512).read_to_end(&mut head).await;
    }
    sniff_bytes(&head)
}

fn sniff_bytes(head: &[u8]) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"\x00\x00\x01\x00", "image/x-icon"),
        (b"\x00\x00\x02\x00", "image/x-icon"),
        (b"\x00\x01\x00\x00", "font/ttf"),
        (b"OTTO", "font/otf"),
        (b"ttcf", "font/collection"),
        (b"wOFF", "font/woff"),
        (b"wOF2", "font/woff2"),
        (b"\x1f\x8b\x08", "application/x-gzip"),
    ];
    if let Some((_, t)) = SIGNATURES.iter().find(|(sig, _)| head.starts_with(sig)) {
        return t;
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

/// The content type of Go's builtin table for the extension of p. None: sniff the bytes.
fn ext_type(p: &str) -> Option<&'static str> {
    let name = p.rsplit('/').next().unwrap_or("");
    let ext = name.rfind('.').map(|i| name[i..].to_ascii_lowercase())?;
    Some(match ext.as_str() {
        ".avif" => "image/avif",
        ".css" => "text/css; charset=utf-8",
        ".gif" => "image/gif",
        ".htm" | ".html" => "text/html; charset=utf-8",
        ".jpeg" | ".jpg" => "image/jpeg",
        ".js" | ".mjs" => "text/javascript; charset=utf-8",
        ".json" => "application/json",
        ".pdf" => "application/pdf",
        ".png" => "image/png",
        ".svg" => "image/svg+xml",
        ".wasm" => "application/wasm",
        ".webp" => "image/webp",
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
    /// an icon, a font with no extension in Go's table, the core module with and
    /// without its gzip copy.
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
        w("fonts/codicon.ttf", b"\x00\x01\x00\x00glyphs");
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
    fn extensions_have_go_builtin_types_only() {
        assert_eq!(
            ext_type("/assets/a.js"),
            Some("text/javascript; charset=utf-8")
        );
        assert_eq!(ext_type("/core/x.wasm"), Some("application/wasm"));
        assert_eq!(ext_type("/x/A.JS"), Some("text/javascript; charset=utf-8"));
        // The shipped image has no system mime table, so these are sniffed.
        assert_eq!(ext_type("/x/a.woff2"), None);
        assert_eq!(ext_type("/x/a.ttf"), None);
        assert_eq!(ext_type("/x/noext"), None);
    }

    #[test]
    fn bytes_sniff_as_net_http_does() {
        assert_eq!(sniff_bytes(b"\x00\x01\x00\x00glyphs"), "font/ttf");
        assert_eq!(sniff_bytes(b"wOF2rest"), "font/woff2");
        assert_eq!(sniff_bytes(b"wOFFrest"), "font/woff");
        assert_eq!(sniff_bytes(b"OTTOrest"), "font/otf");
        assert_eq!(sniff_bytes(b"\x00\x00\x01\x00"), "image/x-icon");
        assert_eq!(sniff_bytes(b"\x1f\x8b\x08x"), "application/x-gzip");
        assert_eq!(sniff_bytes(b"plain text\n"), TEXT);
        assert_eq!(sniff_bytes(b"\x00\x01\x02"), "application/octet-stream");
    }

    #[test]
    fn ranges_parse_as_net_http_does() {
        assert_eq!(parse_range("bytes=0-3", 16), Ok(vec![(0, 4)]));
        assert_eq!(parse_range("bytes=4-", 16), Ok(vec![(4, 12)]));
        assert_eq!(parse_range("bytes=-5", 16), Ok(vec![(11, 5)]));
        assert_eq!(parse_range("bytes=-99", 16), Ok(vec![(0, 16)]));
        assert_eq!(parse_range("bytes=0-99", 16), Ok(vec![(0, 16)]));
        assert_eq!(parse_range("bytes=0-1,4-5", 16), Ok(vec![(0, 2), (4, 2)]));
        assert_eq!(parse_range("bytes=100-", 16), Err(RangeErr::NoOverlap));
        assert_eq!(parse_range("bytes=x", 16), Err(RangeErr::Invalid));
        assert_eq!(parse_range("bytes=3-1", 16), Err(RangeErr::Invalid));
        assert_eq!(parse_range("items=0-1", 16), Err(RangeErr::Invalid));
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
    async fn files_keep_their_types_and_say_they_take_ranges() {
        let dir = build();
        let resp = get(&dir, "GET", "/favicon.svg", &[]).await;
        assert_eq!(header(&resp, "content-type"), Some("image/svg+xml"));
        assert_eq!(header(&resp, "cache-control"), Some("no-cache"));
        assert_eq!(header(&resp, "accept-ranges"), Some("bytes"));
        assert!(header(&resp, "last-modified").unwrap().ends_with(" GMT"));
        let resp = get(&dir, "GET", "/core/worker.js", &[]).await;
        assert_eq!(
            header(&resp, "content-type"),
            Some("text/javascript; charset=utf-8")
        );
        let resp = get(&dir, "GET", "/fonts/codicon.ttf", &[]).await;
        assert_eq!(header(&resp, "content-type"), Some("font/ttf"));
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
    async fn index_html_spellings_redirect_as_go_does() {
        let dir = build();
        let resp = get(&dir, "GET", "/index.html", &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(header(&resp, "location"), Some("./"));
        let resp = get(&dir, "GET", "/favicon.svg/", &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(header(&resp, "location"), Some("../favicon.svg"));
        let resp = get(&dir, "GET", "/index.html?x=1", &[]).await;
        assert_eq!(header(&resp, "location"), Some("./?x=1"));
        // A client route that ends in index.html is redirected too (ServeFile does it).
        let resp = get(&dir, "GET", "/apis/index.html", &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(header(&resp, "location"), Some("./"));
        assert_eq!(header(&resp, "cache-control"), Some("no-cache"));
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
        // The gzip copy is a ServeFile too: refused, and Vary stays while the encoding goes.
        let resp = get(
            &dir,
            "GET",
            "/core/requara-core.wasm/../requara-core.wasm",
            &[("accept-encoding", "gzip")],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(header(&resp, "vary"), Some("Accept-Encoding"));
        assert!(header(&resp, "content-encoding").is_none());
        assert!(header(&resp, "cache-control").is_none());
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
        assert_eq!(
            header(&resp, "content-length"),
            Some("8"),
            "a small encoded file keeps its length, as in Go"
        );
        assert_eq!(body(resp).await, b"gz-bytes");

        let resp = get(&dir, "GET", "/core/requara-core.wasm", &[]).await;
        assert!(header(&resp, "content-encoding").is_none());
        assert_eq!(header(&resp, "content-length"), Some("8"));
        assert_eq!(body(resp).await, b"\0asm-raw");
    }

    #[tokio::test]
    async fn a_single_range_is_a_partial_response() {
        let dir = build();
        let resp = get(&dir, "GET", "/core/worker.js", &[("range", "bytes=0-3")]).await;
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(header(&resp, "content-range"), Some("bytes 0-3/16"));
        assert_eq!(header(&resp, "content-length"), Some("4"));
        assert_eq!(body(resp).await, b"self");

        let resp = get(&dir, "GET", "/core/worker.js", &[("range", "bytes=100-")]).await;
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(header(&resp, "content-range"), Some("bytes */16"));
        assert_eq!(body(resp).await, b"invalid range: failed to overlap\n");

        let resp = get(&dir, "GET", "/core/worker.js", &[("range", "bytes=x")]).await;
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert!(header(&resp, "content-range").is_none());
        assert_eq!(body(resp).await, b"invalid range\n");
    }

    #[tokio::test]
    async fn a_range_only_applies_when_if_range_matches_or_is_absent() {
        let dir = build();
        let resp = get(
            &dir,
            "GET",
            "/core/worker.js",
            &[
                ("range", "bytes=0-3"),
                ("if-range", "Thu, 01 Jan 1970 00:00:00 GMT"),
            ],
        )
        .await;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a stale If-Range sends the whole file"
        );
        assert_eq!(body(resp).await, b"self.onmessage=1");
        let resp = get(
            &dir,
            "GET",
            "/core/worker.js",
            &[("range", "bytes=0-3"), ("if-range", "\"etag\"")],
        )
        .await;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "the file has no ETag, so an ETag never matches"
        );
    }

    #[tokio::test]
    async fn a_current_if_modified_since_is_304() {
        let dir = build();
        let resp = get(
            &dir,
            "GET",
            "/",
            &[("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")],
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
