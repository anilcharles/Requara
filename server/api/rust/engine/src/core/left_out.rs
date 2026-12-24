//! What an export can't hold, as a sentence for the person who exports. The YAML files leave out
//! the contents of attached files; a Postman collection also has no place for a request's
//! settings, for WebSocket requests and for some auth fields.

use super::model::{Auth, Collection, Request};

/// The formats a collection is exported in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Postman,
    Files,
}

/// How many attached files of `r` the export leaves the contents of behind.
fn files(r: &Request, format: Format) -> usize {
    let form = match r.body_mode.as_str() {
        "form-data" => &r.form_data[..],
        _ => &[],
    };
    let form = form
        .iter()
        .filter(|f| f.kind == "file" && !f.value.is_empty());
    let binary = r.body_file.as_ref().is_some_and(|f| {
        // The YAML files keep a binary body's name; a Postman file has nothing of it.
        r.body_mode == "binary"
            && (!f.data.is_empty() || (format == Format::Postman && !f.name.is_empty()))
    });
    form.count() + usize::from(binary)
}

/// Whether a Postman auth block loses fields of `a`.
fn auth_is_cut(a: &Auth) -> bool {
    let any = |fields: &[&String]| fields.iter().any(|f| !f.is_empty());
    match a.kind.as_str() {
        "oauth2" => {
            a.grant_type == "authorization_code"
                || a.client_auth == "body"
                || any(&[&a.auth_url, &a.pkce, &a.audience, &a.refresh_token])
        }
        "jwt" => a.location == "query" || !a.key.is_empty(),
        _ => false,
    }
}

/// Whether a Postman collection can't hold all of this request.
pub fn postman_cuts(r: &Request) -> bool {
    r.is_websocket()
        || !r.settings.is_default()
        || files(r, Format::Postman) > 0
        || auth_is_cut(&r.auth)
}

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(one.to_string()),
        n => Some(many.replace("{n}", &n.to_string())),
    }
}

/// "Left out: …", or an empty text when the export has everything. ASCII only: the server sends
/// it as a header.
pub fn left_out(c: &Collection, format: Format) -> String {
    let postman = format == Format::Postman;
    let sent: Vec<&Request> = c
        .requests
        .iter()
        .filter(|r| !(postman && r.is_websocket()))
        .collect();
    let of = |f: &dyn Fn(&Request) -> bool| sent.iter().filter(|r| postman && f(r)).count();
    let parts: Vec<String> = [
        count(
            c.requests.len() - sent.len(),
            "1 WebSocket request",
            "{n} WebSocket requests",
        ),
        count(
            of(&|r| !r.settings.is_default()),
            "the settings of 1 request",
            "the settings of {n} requests",
        ),
        count(
            of(&|r| auth_is_cut(&r.auth)),
            "some auth fields of 1 request",
            "some auth fields of {n} requests",
        ),
        count(
            sent.iter().map(|r| files(r, format)).sum(),
            "the contents of 1 attached file",
            "the contents of {n} attached files",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    match parts.split_last() {
        None => String::new(),
        Some((last, [])) => format!("Left out: {last}."),
        Some((last, rest)) => format!("Left out: {} and {last}.", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{files, postman};
    use serde_json::json;

    fn collection() -> Collection {
        serde_json::from_value(json!({"name": "Shop", "auth": {"type": "inherit"}, "requests": [
            {"name": "Upload", "method": "POST", "url": "https://a.test", "bodyMode": "form-data",
                "formData": [{"key": "f", "type": "file", "fileName": "a.txt", "value": "aGk=", "enabled": true}],
                "auth": {"type": "inherit"},
                "settings": {"followRedirects": false, "verifySSL": false, "encodeURL": true, "timeoutMs": 500,
                    "proxy": "http://p.test:3128", "clientCert": "-----BEGIN-----\nMIIB\n-----END-----\n",
                    "clientKey": "{{key}}", "caCert": "ca"}},
            {"name": "Put", "method": "PUT", "url": "https://a.test", "bodyMode": "binary",
                "bodyFile": {"name": "b.bin", "contentType": "image/png", "data": "aGk="}, "auth": {"type": "inherit"}},
            {"kind": "websocket", "name": "Live", "method": "GET", "url": "wss://a.test", "bodyMode": "none",
                "auth": {"type": "inherit"}, "messages": [{"id": "m1", "name": "ping", "body": "{\"a\": 1}"}]},
        ]}))
        .unwrap()
    }

    /// #1102: the YAML files keep everything but the contents of attached files.
    #[test]
    fn files_keep_settings_and_websocket_requests() {
        let c = collection();
        let back = files::parse_files(&files::export_files(&c).unwrap()).unwrap();
        let mut want = c.clone();
        want.requests[0].form_data[0].value.clear();
        want.requests[1].body_file.as_mut().unwrap().data.clear();
        assert_eq!(back, want);
        assert_eq!(
            left_out(&c, Format::Files),
            "Left out: the contents of 2 attached files."
        );
        assert_eq!(left_out(&back, Format::Files), "");
    }

    #[test]
    fn a_postman_file_has_no_websocket_requests_and_says_what_is_missing() {
        let c = collection();
        let back = postman::parse_postman(postman::export_postman(&c).as_bytes()).unwrap();
        let names: Vec<&str> = back.requests.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Upload", "Put"]);
        assert_eq!(
            left_out(&c, Format::Postman),
            "Left out: 1 WebSocket request, the settings of 1 request and the contents of 2 attached files."
        );
        assert_eq!(left_out(&Collection::default(), Format::Postman), "");
    }
}
