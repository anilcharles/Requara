//! What an MCP caller gets back (internal/api/mcpredact.go, issue #980): every JSON answer, an
//! error too, has each secret value of the workspace masked in its text values, wherever it
//! appears. What is stored, and what other clients get, is not touched here. A change written
//! back from a masked answer keeps the stored value of a field that comes back as it was read,
//! and is refused when a changed field holds the mask.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request},
    http::{HeaderValue, Method, StatusCode, header},
    response::Response,
};
use tower::ServiceExt;

use super::errors::{go_json_string, http_error, server_error};
use super::identify::Principal;
use crate::routes::AppState;
use crate::runner::helpers::MASK;

/// The largest body read here, as Go's maxRequestBody.
const MAX_BODY: usize = 16 << 20;

/// The route table, for the read of what a change replaces (stored_for).
pub type Routes = Arc<OnceLock<Router>>;

/// Go's serveMCP, the answer half: masks a JSON answer for p. When the secrets can't be read the
/// MCP caller gets an error, never an unmasked answer.
pub async fn mask_answer(s: &AppState, p: &Principal, res: Response) -> Response {
    if !is_json(res.headers()) {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let bytes = match to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return server_error(&e),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Response::from_parts(parts, Body::from(bytes));
    }
    let secrets = match workspace_secrets(s, &p.workspace_id).await {
        Ok(v) => v,
        Err(e) => return server_error(&format!("{e:#}")),
    };
    let list = mask_list(&secrets);
    if list.is_empty() {
        return Response::from_parts(parts, Body::from(bytes));
    }
    let masked = match mask_json(&bytes, &list) {
        Ok(m) => m,
        Err(e) => return server_error(&format!("mask the answer for MCP: {e}")),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(masked))
}

fn is_json(h: &axum::http::HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
}

/// A decoded JSON value that keeps each number's text, as Go's decoder with UseNumber does, so
/// a value written back is the value given: no digits lost, 0.10 stays 0.10. Objects keep the
/// last value of a key given twice, as Go's map does.
#[derive(Clone, Debug)]
enum J {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

/// Equal as decoded values: an object's keys in any order, numbers by their text.
impl PartialEq for J {
    fn eq(&self, other: &J) -> bool {
        match (self, other) {
            (J::Null, J::Null) => true,
            (J::Bool(a), J::Bool(b)) => a == b,
            (J::Num(a), J::Num(b)) | (J::Str(a), J::Str(b)) => a == b,
            (J::Arr(a), J::Arr(b)) => a == b,
            (J::Obj(a), J::Obj(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v == v2))
            }
            _ => false,
        }
    }
}

impl J {
    /// One JSON value, or None when raw isn't one.
    fn parse(raw: &[u8]) -> Option<J> {
        serde_json::from_slice::<serde::de::IgnoredAny>(raw).ok()?;
        let text = std::str::from_utf8(raw).ok()?;
        let mut at = 0;
        let v = J::value(text, &mut at)?;
        text[at..].trim().is_empty().then_some(v)
    }

    fn value(t: &str, at: &mut usize) -> Option<J> {
        let skip = |at: &mut usize| {
            while t[*at..].starts_with([' ', '\t', '\n', '\r']) {
                *at += 1;
            }
        };
        skip(at);
        let rest = &t[*at..];
        let v = match rest.as_bytes().first()? {
            b'{' => {
                *at += 1;
                let mut items: Vec<(String, J)> = vec![];
                loop {
                    skip(at);
                    if t[*at..].starts_with('}') {
                        *at += 1;
                        break;
                    }
                    let J::Str(k) = J::value(t, at)? else {
                        return None;
                    };
                    skip(at);
                    *at += 1; // ':'
                    let v = J::value(t, at)?;
                    match items.iter_mut().find(|(key, _)| *key == k) {
                        Some(item) => item.1 = v,
                        None => items.push((k, v)),
                    }
                    skip(at);
                    if t[*at..].starts_with(',') {
                        *at += 1;
                    }
                }
                J::Obj(items)
            }
            b'[' => {
                *at += 1;
                let mut items = vec![];
                loop {
                    skip(at);
                    if t[*at..].starts_with(']') {
                        *at += 1;
                        break;
                    }
                    items.push(J::value(t, at)?);
                    skip(at);
                    if t[*at..].starts_with(',') {
                        *at += 1;
                    }
                }
                J::Arr(items)
            }
            b'"' => {
                let bytes = rest.as_bytes();
                let mut i = 1;
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                *at += i + 1;
                J::Str(serde_json::from_str(&rest[..=i]).ok()?)
            }
            b't' => {
                *at += 4;
                J::Bool(true)
            }
            b'f' => {
                *at += 5;
                J::Bool(false)
            }
            b'n' => {
                *at += 4;
                J::Null
            }
            _ => {
                let n = rest
                    .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
                    .unwrap_or(rest.len());
                *at += n;
                J::Num(rest[..n].to_string())
            }
        };
        Some(v)
    }

    fn get(&self, k: &str) -> &J {
        match self {
            J::Obj(items) => items
                .iter()
                .find(|(key, _)| key == k)
                .map_or(&J::Null, |i| &i.1),
            _ => &J::Null,
        }
    }

    /// The value as Go's encoder writes it: strings escaped as Go escapes them; with sorted,
    /// object keys in order, as Go writes a map.
    fn write(&self, out: &mut String, sorted: bool) {
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Num(n) => out.push_str(n),
            J::Str(s) => out.push_str(&go_json_string(s)),
            J::Arr(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    x.write(out, sorted);
                }
                out.push(']');
            }
            J::Obj(items) => {
                let mut order: Vec<&(String, J)> = items.iter().collect();
                if sorted {
                    order.sort_by(|a, b| a.0.cmp(&b.0));
                }
                out.push('{');
                for (i, (k, x)) in order.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&go_json_string(k));
                    out.push(':');
                    x.write(out, sorted);
                }
                out.push('}');
            }
        }
    }

    fn text(&self, sorted: bool) -> String {
        let mut out = String::new();
        self.write(&mut out, sorted);
        out
    }
}

/// Go's maskJSON: the answer with the secrets masked in its text values, written as Go's encoder
/// writes a decoded value (object keys sorted, HTML escaped, newline at the end). Numbers, object
/// keys, ids and timestamps are left as they are, so a secret made of digits can't change one.
fn mask_json(raw: &[u8], list: &[String]) -> Result<String, String> {
    let mut v = J::parse(raw).ok_or("the answer isn't one JSON value")?;
    mask_value(&mut v, "", list);
    Ok(v.text(true) + "\n")
}

/// The secrets to mask, longer first so one that contains another is masked whole. Like the
/// runner, it leaves ones under 4 bytes.
fn mask_list(secrets: &[String]) -> Vec<String> {
    let mut list: Vec<String> = secrets.iter().filter(|s| s.len() >= 4).cloned().collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    list
}

/// Keys that hold ids and timestamps, which the server makes.
fn unmasked(key: &str) -> bool {
    key == "id" || key.ends_with("Id") || key.ends_with("ID") || key.ends_with("At")
}

fn mask_value(v: &mut J, key: &str, list: &[String]) {
    match v {
        J::Str(s) if !unmasked(key) => *s = mask_text(s, list),
        J::Obj(m) => {
            for (k, x) in m.iter_mut() {
                mask_value(x, k, list);
            }
        }
        J::Arr(a) => a.iter_mut().for_each(|x| mask_value(x, key, list)),
        _ => {}
    }
}

fn mask_text(s: &str, list: &[String]) -> String {
    let mut s = s.to_string();
    for sec in list {
        s = s.replace(sec.as_str(), MASK);
    }
    s
}

fn holds_mask(v: &J) -> bool {
    match v {
        J::Str(s) => s.contains(MASK),
        J::Obj(m) => m.iter().any(|(_, x)| holds_mask(x)),
        J::Arr(a) => a.iter().any(holds_mask),
        _ => false,
    }
}

/// Go's unmaskWrite: a change made through MCP whose JSON body holds the mask, however the
/// client escaped it. A text value with the mask is put back to the stored value at the same
/// place when it is that value masked; a list item, to the one stored item it was read from.
/// Anything else with the mask is refused. The stored values are what GET on the same path
/// answers. Err is the answer to give instead.
pub async fn unmask_write(
    s: &AppState,
    routes: &Routes,
    req: Request,
) -> Result<Request, Response> {
    let method = req.method().clone();
    if method == Method::GET || method == Method::HEAD {
        return Ok(req);
    }
    let (mut parts, body) = req.into_parts();
    // As Go's io.LimitReader(maxRequestBody+1): a longer body is cut there and passed on, and
    // the handler answers it as too large.
    let raw = match read_at_most(body, MAX_BODY + 1).await {
        Ok(b) => b,
        Err(_) => {
            return Err(http_error(
                StatusCode::BAD_REQUEST,
                "Couldn't read the request body",
            ));
        }
    };
    let input = match first_value(&raw) {
        Some(v) if holds_mask(&v) => v,
        // The handler says what is wrong with a body that doesn't decode.
        _ => return Ok(Request::from_parts(parts, Body::from(raw))),
    };
    let path = parts.uri.path().to_string();
    let Ok(p) = crate::routes::authenticate(&s.pool, &method, &path, &parts.headers).await else {
        return Ok(Request::from_parts(parts, Body::from(raw))); // the handler refuses it
    };
    let mut stored = J::Null;
    let mut list = vec![];
    if method == Method::PUT || method == Method::PATCH {
        stored = stored_for(routes, &parts).await;
        list = match workspace_secrets(s, &p.workspace_id).await {
            Ok(v) => mask_list(&v),
            Err(e) => return Err(server_error(&format!("{e:#}"))),
        };
    }
    let mut input = input;
    if let Err(at) = unmask_value(&mut input, &stored, "", "", &list) {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            &format!(
                "{at} holds {MASK}, which stands for a secret value in what MCP reads. Give the value \
                 itself, leave the field as it was read, or make this change in the Requara app."
            ),
        ));
    }
    let body = input.text(false);
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(body.len() as u64));
    Ok(Request::from_parts(parts, Body::from(body)))
}

/// The first JSON value of a body, read as the handlers read it (http::body::decode_json): what
/// follows it is ignored, and a byte that isn't UTF-8 is U+FFFD, as in Go.
fn first_value(raw: &[u8]) -> Option<J> {
    let end = super::gojson::scan(raw).ok()?;
    J::parse(String::from_utf8_lossy(&raw[..end]).as_bytes())
}

/// The first max bytes of body, or all of it when it is shorter.
async fn read_at_most(body: Body, max: usize) -> Result<Vec<u8>, axum::Error> {
    use futures::StreamExt;
    let mut out = Vec::new();
    let mut stream = body.into_data_stream();
    while out.len() < max {
        let Some(chunk) = stream.next().await else {
            break;
        };
        let chunk = chunk?;
        let room = max - out.len();
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    Ok(out)
}

/// unmask_write's walk over v, with stored at the same place (Null when there is none). at is
/// the path to v; Err names the first refused value.
fn unmask_value(v: &mut J, stored: &J, key: &str, at: &str, list: &[String]) -> Result<(), String> {
    match v {
        J::Str(text) => {
            if !text.contains(MASK) {
                return Ok(());
            }
            if let J::Str(st) = stored
                && (text == st || (!unmasked(key) && mask_text(st, list) == *text))
            {
                *text = st.clone();
                return Ok(());
            }
            Err(if at.is_empty() {
                "The body".into()
            } else {
                at.into()
            })
        }
        J::Obj(m) => {
            let mut order: Vec<usize> = (0..m.len()).collect();
            order.sort_by(|a, b| m[*a].0.cmp(&m[*b].0));
            for i in order {
                let (k, x) = &mut m[i];
                unmask_value(x, stored.get(k), k, &join(at, k), list)?;
            }
            Ok(())
        }
        J::Arr(items) => {
            // An item is matched to the stored item it was read from, not to the one at its
            // index: items may have been removed, added or moved.
            let st: &[J] = match stored {
                J::Arr(st) => st,
                _ => &[],
            };
            for (i, x) in items.iter_mut().enumerate() {
                if !holds_mask(x) {
                    continue;
                }
                let mut from: Vec<&J> = vec![];
                for sx in st {
                    let mut read = sx.clone();
                    mask_value(&mut read, key, list);
                    if read == *x && !from.contains(&sx) {
                        from.push(sx);
                    }
                }
                if from.len() != 1 {
                    return Err(join(at, &i.to_string()));
                }
                *x = from[0].clone();
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn join(at: &str, k: &str) -> String {
    if at.is_empty() {
        k.to_string()
    } else {
        format!("{at}.{k}")
    }
}

/// Go's storedFor: GET on the path of a change, as the caller and unmasked. Null when there is
/// nothing to read there.
async fn stored_for(routes: &Routes, parts: &axum::http::request::Parts) -> J {
    let Some(router) = routes.get() else {
        return J::Null;
    };
    let mut get = Request::builder()
        .method(Method::GET)
        .uri(parts.uri.clone());
    for h in [
        header::AUTHORIZATION.as_str(),
        header::COOKIE.as_str(),
        "x-workspace",
    ] {
        for v in parts.headers.get_all(h) {
            get = get.header(h, v);
        }
    }
    let Ok(mut get) = get.body(Body::empty()) else {
        return J::Null;
    };
    if let Some(c) = parts.extensions.get::<ConnectInfo<SocketAddr>>() {
        get.extensions_mut().insert(*c);
    }
    let Ok(res) = router.clone().oneshot(get).await;
    if res.status() != StatusCode::OK || !is_json(res.headers()) {
        return J::Null;
    }
    match to_bytes(res.into_body(), usize::MAX).await {
        Ok(b) => J::parse(&b).unwrap_or(J::Null),
        Err(_) => J::Null,
    }
}

/// Go's workspaceSecrets: every stored secret value that can be decrypted, in every
/// environment, enabled or not.
pub async fn workspace_secrets(s: &AppState, ws: &str) -> anyhow::Result<Vec<String>> {
    if ws.is_empty() {
        return Ok(vec![]);
    }
    let sealed: Vec<String> = sqlx::query_scalar(
        "SELECT v.ciphertext FROM env_vars v JOIN environments e ON e.id = v.env_id
         WHERE e.workspace_id=$1::uuid AND v.kind='secret' AND v.ciphertext <> ''",
    )
    .bind(ws)
    .fetch_all(&s.pool)
    .await?;
    if sealed.is_empty() {
        return Ok(vec![]);
    }
    let store = s
        .store
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("no secrets provider to decrypt the secrets with"))?;
    let (plain, ok) = store.decrypt_batch(&format!("ws-{ws}"), &sealed).await?;
    Ok(plain
        .into_iter()
        .zip(ok)
        .filter_map(|(p, ok)| ok.then_some(p))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(s: &[&str]) -> Vec<String> {
        mask_list(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn j(text: &str) -> J {
        J::parse(text.as_bytes()).expect(text)
    }

    #[test]
    fn numbers_ids_and_keys_are_left_as_they_are() {
        let raw = br#"{"id":"ab1234","createdAt":"2026-1234","n":1234,"1234":"x 1234 y","list":["1234",{"workspaceId":"1234"}],"q":"<1234>","big":123456789012345678901234,"f":0.10,"e":1e3}"#;
        assert_eq!(
            mask_json(raw, &list(&["1234", "abc"])).unwrap(),
            format!(
                "{{\"1234\":\"x {MASK} y\",\"big\":123456789012345678901234,\"createdAt\":\"2026-1234\",\"e\":1e3,\"f\":0.10,\"id\":\"ab1234\",\"list\":[\"{MASK}\",{{\"workspaceId\":\"1234\"}}],\"n\":1234,\"q\":\"\\u003c{MASK}\\u003e\"}}\n"
            )
        );
    }

    #[test]
    fn json_is_read_and_written_back_as_given() {
        let text = r#"{"a":[1,-2.50,3e-7,true,false,null,"x\"\\é•"],"b":{},"c":[],"a2":{"k":"v"}}"#;
        assert_eq!(
            j(text).text(false),
            "{\"a\":[1,-2.50,3e-7,true,false,null,\"x\\\"\\\\é•\"],\"b\":{},\"c\":[],\"a2\":{\"k\":\"v\"}}"
        );
        assert_eq!(j(r#"{"k":1,"k":2}"#).text(false), r#"{"k":2}"#);
        assert!(J::parse(b"{\"a\":1} x").is_none());
        assert!(J::parse(b"[1,]").is_none());
        // The first value is what counts, as the handlers read it.
        let mask_in = |after: &[u8]| {
            let mut b = format!(r#"{{"set":{{"a":"{MASK}","x":""#).into_bytes();
            b.extend_from_slice(b"\xff\"}}");
            b.extend_from_slice(after);
            first_value(&b).is_some_and(|v| holds_mask(&v))
        };
        assert!(mask_in(b""), "a byte that isn't UTF-8");
        assert!(mask_in(b" {}"), "something after the value");
        assert!(mask_in(b" x"));
        // An escaped mask is the mask.
        assert!(holds_mask(&j(r#"{"v":"••••••••"}"#)));
    }

    #[test]
    fn a_written_back_item_is_matched_to_the_one_it_was_read_from() {
        let l = list(&["sec-one", "sec-two"]);
        let h = |k: &str, v: &str| format!(r#"{{"key":"{k}","value":"{v}"}}"#);
        let headers = |items: &[String]| j(&format!(r#"{{"headers":[{}]}}"#, items.join(",")));
        let stored = headers(&[h("A", "sec-one"), h("B", "sec-two"), h("C", "plain")]);
        // Reversed, then one deleted: each secret stays with its own header.
        let mut v = headers(&[h("C", "plain"), h("B", MASK), h("A", MASK)]);
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(
            v,
            headers(&[h("C", "plain"), h("B", "sec-two"), h("A", "sec-one")])
        );
        let mut v = headers(&[h("B", MASK)]);
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(v, headers(&[h("B", "sec-two")]));
        // A new item, or one that could be two, is refused.
        let mut v = headers(&[h("X", MASK)]);
        assert_eq!(
            unmask_value(&mut v, &stored, "", "", &l),
            Err("headers.0".into())
        );
        let twins = headers(&[h("X", "sec-one"), h("X", "sec-two")]);
        let mut v = headers(&[h("X", MASK)]);
        assert!(unmask_value(&mut v, &twins, "", "", &l).is_err());
        // A field: kept when it is the stored value masked, refused when changed.
        let stored = j(r#"{"url":"https://a.test/?k=sec-one","n":0.10}"#);
        let mut v = j(&format!(r#"{{"url":"https://a.test/?k={MASK}","n":0.10}}"#));
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(v.text(false), stored.text(false));
        let mut v = j(&format!(r#"{{"url":"https://b.test/?k={MASK}"}}"#));
        assert_eq!(unmask_value(&mut v, &stored, "", "", &l), Err("url".into()));
        let mut v = j(&format!(r#"{{"set":{{"a":"{MASK}"}}}}"#));
        assert_eq!(
            unmask_value(&mut v, &J::Null, "", "", &l),
            Err("set.a".into())
        );
    }
}
