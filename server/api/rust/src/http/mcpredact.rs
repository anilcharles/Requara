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
use serde_json::Value;
use tower::ServiceExt;

use super::errors::{go_json, http_error, server_error};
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

/// Go's maskJSON: the answer with the secrets masked in its text values, written as Go's encoder
/// writes a decoded value (object keys sorted, HTML escaped, newline at the end). Numbers, object
/// keys, ids and timestamps are left as they are, so a secret made of digits can't change one.
fn mask_json(raw: &[u8], list: &[String]) -> Result<String, String> {
    let mut v: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    mask_value(&mut v, "", list);
    sort_keys(&mut v);
    go_json(&v).map(|s| s + "\n").map_err(|e| e.to_string())
}

fn sort_keys(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.sort_keys();
            m.values_mut().for_each(sort_keys);
        }
        Value::Array(a) => a.iter_mut().for_each(sort_keys),
        _ => {}
    }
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

fn mask_value(v: &mut Value, key: &str, list: &[String]) {
    match v {
        Value::String(s) if !unmasked(key) => *s = mask_text(s, list),
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                mask_value(x, k, list);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| mask_value(x, key, list)),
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

fn holds_mask(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains(MASK),
        Value::Object(m) => m.values().any(holds_mask),
        Value::Array(a) => a.iter().any(holds_mask),
        _ => false,
    }
}

/// Go's unmaskWrite: a change made through MCP whose JSON body holds the mask. A text value with
/// the mask is put back to the stored value at the same place when it is that value masked; a
/// list item, to the one stored item it was read from. Anything else with the mask is refused.
/// The stored values are what GET on the same path answers. Err is the answer to give instead.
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
    let Ok(raw) = to_bytes(body, MAX_BODY + 1).await else {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "Couldn't read the request body",
        ));
    };
    let lower = String::from_utf8_lossy(&raw).to_lowercase();
    if !lower.contains(MASK) && !lower.contains("\\u2022") {
        return Ok(Request::from_parts(parts, Body::from(raw)));
    }
    let Ok(mut input) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(Request::from_parts(parts, Body::from(raw))); // the handler says what is wrong
    };
    let path = parts.uri.path().to_string();
    let Ok(p) = crate::routes::authenticate(&s.pool, &method, &path, &parts.headers).await else {
        return Ok(Request::from_parts(parts, Body::from(raw))); // the handler refuses it
    };
    let mut stored = Value::Null;
    let mut list = vec![];
    if method == Method::PUT || method == Method::PATCH {
        stored = stored_for(routes, &parts).await;
        list = match workspace_secrets(s, &p.workspace_id).await {
            Ok(v) => mask_list(&v),
            Err(e) => return Err(server_error(&format!("{e:#}"))),
        };
    }
    if let Err(at) = unmask_value(&mut input, &stored, "", "", &list) {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            &format!(
                "{at} holds {MASK}, which stands for a secret value in what MCP reads. Give the value \
                 itself, leave the field as it was read, or make this change in the Requara app."
            ),
        ));
    }
    let body = serde_json::to_vec(&input).map_err(|e| server_error(&e))?;
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(body.len() as u64));
    Ok(Request::from_parts(parts, Body::from(body)))
}

/// unmask_write's walk over v, with stored at the same place (Null when there is none). at is
/// the path to v; Err names the first refused value.
fn unmask_value(
    v: &mut Value,
    stored: &Value,
    key: &str,
    at: &str,
    list: &[String],
) -> Result<(), String> {
    match v {
        Value::String(text) => {
            if !text.contains(MASK) {
                return Ok(());
            }
            if let Value::String(st) = stored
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
        Value::Object(m) => {
            let mut keys: Vec<String> = m.keys().cloned().collect();
            keys.sort();
            for k in keys {
                let st = stored.get(&k).unwrap_or(&Value::Null);
                if let Some(x) = m.get_mut(&k) {
                    unmask_value(x, st, &k, &join(at, &k), list)?;
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            // An item is matched to the stored item it was read from, not to the one at its
            // index: items may have been removed, added or moved.
            let st = stored.as_array().map(Vec::as_slice).unwrap_or(&[]);
            for (i, x) in items.iter_mut().enumerate() {
                if !holds_mask(x) {
                    continue;
                }
                let mut from: Vec<&Value> = vec![];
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
async fn stored_for(routes: &Routes, parts: &axum::http::request::Parts) -> Value {
    let Some(router) = routes.get() else {
        return Value::Null;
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
        return Value::Null;
    };
    if let Some(c) = parts.extensions.get::<ConnectInfo<SocketAddr>>() {
        get.extensions_mut().insert(*c);
    }
    let Ok(res) = router.clone().oneshot(get).await;
    if res.status() != StatusCode::OK || !is_json(res.headers()) {
        return Value::Null;
    }
    match to_bytes(res.into_body(), usize::MAX).await {
        Ok(b) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// Go's workspaceSecrets: every stored secret value that can be decrypted, in every
/// environment, enabled or not.
async fn workspace_secrets(s: &AppState, ws: &str) -> anyhow::Result<Vec<String>> {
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
    let bao = s
        .bao
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("no OpenBao to decrypt the secrets with"))?;
    let (plain, ok) = bao.decrypt_batch(&format!("ws-{ws}"), &sealed).await?;
    Ok(plain
        .into_iter()
        .zip(ok)
        .filter_map(|(p, ok)| ok.then_some(p))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(s: &[&str]) -> Vec<String> {
        mask_list(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn numbers_ids_and_keys_are_left_as_they_are() {
        let raw = br#"{"id":"ab1234","createdAt":"2026-1234","n":1234,"1234":"x 1234 y","list":["1234",{"workspaceId":"1234"}],"q":"<1234>"}"#;
        assert_eq!(
            mask_json(raw, &list(&["1234", "abc"])).unwrap(),
            format!(
                "{{\"1234\":\"x {MASK} y\",\"createdAt\":\"2026-1234\",\"id\":\"ab1234\",\"list\":[\"{MASK}\",{{\"workspaceId\":\"1234\"}}],\"n\":1234,\"q\":\"\\u003c{MASK}\\u003e\"}}\n"
            )
        );
    }

    #[test]
    fn a_written_back_item_is_matched_to_the_one_it_was_read_from() {
        let l = list(&["sec-one", "sec-two"]);
        let h = |k: &str, v: &str| json!({"key": k, "value": v});
        let stored = json!({"headers": [h("A", "sec-one"), h("B", "sec-two"), h("C", "plain")]});
        // Reversed, then one deleted: each secret stays with its own header.
        let mut v = json!({"headers": [h("C", "plain"), h("B", MASK), h("A", MASK)]});
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(
            v,
            json!({"headers": [h("C", "plain"), h("B", "sec-two"), h("A", "sec-one")]})
        );
        let mut v = json!({"headers": [h("B", MASK)]});
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(v, json!({"headers": [h("B", "sec-two")]}));
        // A new item, or one that could be two, is refused.
        let mut v = json!({"headers": [h("X", MASK)]});
        assert_eq!(
            unmask_value(&mut v, &stored, "", "", &l),
            Err("headers.0".into())
        );
        let twins = json!({"headers": [h("X", "sec-one"), h("X", "sec-two")]});
        let mut v = json!({"headers": [h("X", MASK)]});
        assert!(unmask_value(&mut v, &twins, "", "", &l).is_err());
        // A field: kept when it is the stored value masked, refused when changed.
        let stored = json!({"url": "https://a.test/?k=sec-one"});
        let mut v = json!({"url": format!("https://a.test/?k={MASK}")});
        unmask_value(&mut v, &stored, "", "", &l).unwrap();
        assert_eq!(v, stored);
        let mut v = json!({"url": format!("https://b.test/?k={MASK}")});
        assert_eq!(unmask_value(&mut v, &stored, "", "", &l), Err("url".into()));
        let mut v = json!({"set": {"a": MASK}});
        assert_eq!(
            unmask_value(&mut v, &Value::Null, "", "", &l),
            Err("set.a".into())
        );
    }
}
