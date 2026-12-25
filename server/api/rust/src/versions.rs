//! Version history: what of a request is kept when it is saved or deleted, how it is compared
//! and how it is put back.
//!
//! Nothing kept here holds a secret value. A snapshot is the request with its credentials
//! masked (by the rules Ask Requara uses, plus the workspace's stored secrets), so restoring one
//! takes each hidden value from the request as it is now. `{{variables}}` are kept: they name a
//! secret, they don't hold it.

use std::collections::BTreeMap;

use requara_ask::mask::{MASK, Masker};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The fields of a request that a version holds, and what each is called.
pub const FIELDS: [(&str, &str); 14] = [
    ("name", "name"),
    ("method", "method"),
    ("url", "URL"),
    ("params", "parameters"),
    ("headers", "headers"),
    ("bodyMode", "body type"),
    ("body", "body"),
    ("formData", "form fields"),
    ("bodyFile", "file"),
    ("auth", "authorization"),
    ("preScript", "pre-request script"),
    ("postScript", "test script"),
    ("settings", "settings"),
    ("messages", "messages"),
];

const FILE_REF: &str = "sha256:";

/// The same for an environment.
pub const ENVIRONMENT_FIELDS: [(&str, &str); 3] = [
    ("name", "name"),
    ("color", "color"),
    ("variables", "variables"),
];

/// The same for a collection's settings.
pub const COLLECTION_FIELDS: [(&str, &str); 6] = [
    ("name", "name"),
    ("description", "description"),
    ("variables", "variables"),
    ("auth", "authorization"),
    ("preScript", "pre-request script"),
    ("postScript", "post-response script"),
];

/// A request document (as the API writes it) ready to be kept: the files it holds, by hash, and
/// the rest with every secret masked.
pub fn snapshot(doc: &Value, masker: &Masker) -> (Value, BTreeMap<String, String>) {
    let mut doc = doc.clone();
    let mut files = BTreeMap::new();
    for_each_file(&mut doc, &mut |data| {
        if !data.is_empty() {
            let hash = hex::encode(Sha256::digest(data.as_bytes()));
            files.insert(hash.clone(), std::mem::take(data));
            *data = format!("{FILE_REF}{hash}");
        }
    });
    // The file references are set aside: a masker reads long random text as a credential.
    let mut refs = vec![];
    for_each_file(&mut doc, &mut |data| refs.push(std::mem::take(data)));
    let mut masked = masker.value(&doc);
    let mut refs = refs.into_iter();
    for_each_file(&mut masked, &mut |data| {
        *data = refs.next().unwrap_or_default();
    });
    (masked, files)
}

/// The hashes of the files a snapshot refers to.
pub fn file_refs(snap: &Value) -> Vec<String> {
    let mut out = vec![];
    for_each_file(&mut snap.clone(), &mut |data| {
        if let Some(h) = data.strip_prefix(FILE_REF) {
            out.push(h.to_string());
        }
    });
    out
}

/// Puts each file back in place of its reference; one that is gone is left empty.
pub fn put_files(snap: &mut Value, files: &BTreeMap<String, String>) {
    for_each_file(snap, &mut |data| {
        if let Some(h) = data.strip_prefix(FILE_REF) {
            *data = files.get(h).cloned().unwrap_or_default();
        }
    });
}

/// The base64 of the binary body and of each file field.
fn for_each_file(doc: &mut Value, f: &mut dyn FnMut(&mut String)) {
    if let Some(Value::String(s)) = doc.get_mut("bodyFile").and_then(|b| b.get_mut("data")) {
        f(s);
    }
    if let Some(Value::Array(rows)) = doc.get_mut("formData") {
        for row in rows {
            if row.get("type").and_then(Value::as_str) == Some("file")
                && let Some(Value::String(s)) = row.get_mut("value")
            {
                f(s);
            }
        }
    }
}

/// Whether a value that the snapshots hide is different between the two requests.
pub fn secrets_differ(old: &Value, old_kept: &Value, new: &Value, new_kept: &Value) -> bool {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => a.iter().any(|(k, x)| {
            b.get(k)
                .is_some_and(|y| secrets_differ(x, &old_kept[k], y, &new_kept[k]))
        }),
        (Value::Array(a), Value::Array(b)) => a
            .iter()
            .zip(b)
            .enumerate()
            .any(|(i, (x, y))| secrets_differ(x, &old_kept[i], y, &new_kept[i])),
        _ => old != new && old_kept == new_kept && holds_mask(old_kept),
    }
}

fn holds_mask(v: &Value) -> bool {
    requara_ask::mask::holds_mask(v)
}

/// A kept request made whole again: each hidden value comes from `current` (the request as it is
/// now, or Null for a deleted one), and what can't is left empty. The second result names the
/// fields where something was left out.
pub fn reveal(kept: &Value, current: &Value, masker: &Masker) -> (Value, Vec<String>) {
    let shown = snapshot(current, masker).0;
    let mut out = kept.clone();
    let mut missing = vec![];
    if let Value::Object(m) = &mut out {
        for (key, v) in m.iter_mut() {
            let mut lost = false;
            unmask(v, &current[key], &shown[key], &mut lost);
            if lost {
                let label = FIELDS
                    .iter()
                    .chain(&COLLECTION_FIELDS)
                    .find(|(k, _)| k == key)
                    .map_or(key.as_str(), |(_, l)| l);
                missing.push(label.to_string());
            }
        }
    }
    (out, missing)
}

/// `raw` is the current value at this place and `shown` what a snapshot of it would hold.
fn unmask(v: &mut Value, raw: &Value, shown: &Value, lost: &mut bool) {
    if !holds_mask(v) {
        return;
    }
    if *v == *shown && !raw.is_null() {
        *v = raw.clone();
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                unmask(x, &raw[k], &shown[k], lost);
            }
        }
        Value::Array(items) => {
            let empty = vec![];
            let raws = raw.as_array().unwrap_or(&empty);
            let showns = shown.as_array().unwrap_or(&empty);
            let name = |v: &Value| {
                ["key", "name"]
                    .iter()
                    .find_map(|k| v.get(*k)?.as_str().map(str::to_string))
            };
            let kept = items.clone();
            for (i, x) in items.iter_mut().enumerate() {
                let found = counterpart(&kept, i, showns, |a, b| a == b).or_else(|| {
                    name(x)?;
                    counterpart(&kept, i, showns, |a, b| name(a) == name(b))
                });
                let (r, s) = found
                    .and_then(|j| Some((raws.get(j)?, showns.get(j)?)))
                    .unwrap_or((&Value::Null, &Value::Null));
                unmask(x, r, s, lost);
            }
        }
        Value::String(text) => {
            let now = raw.as_str().unwrap_or_default();
            let now_shown = shown.as_str().unwrap_or_default();
            if let Some(t) = by_line(text, now, now_shown) {
                *text = t;
            } else if !now.is_empty() && !text.contains('\n') && is_credential(text) {
                // A field that is only a credential keeps the one it has now.
                *text = now.to_string();
            }
            if text.contains(MASK) {
                *text = text.replace(MASK, "").trim_end().to_string();
                *lost = true;
            }
        }
        _ => {}
    }
}

/// A hidden value on its own, with or without its scheme ("Bearer ••••••••").
fn is_credential(s: &str) -> bool {
    s.strip_suffix(MASK)
        .is_some_and(|scheme| scheme.len() <= 20 && !scheme.contains(['=', '/', '?']))
}

/// Which of `now` stands for `kept[i]`: the one like it, and among several alike the one in the
/// same turn. None when there are more or fewer of them now: any could be the wrong one, and a
/// wrong secret is worse than a missing one, which the person is told about.
fn counterpart<T>(
    kept: &[T],
    i: usize,
    now: &[T],
    alike: impl Fn(&T, &T) -> bool,
) -> Option<usize> {
    let this = &kept[i];
    let turn = kept[..i].iter().filter(|k| alike(k, this)).count();
    let all = kept.iter().filter(|k| alike(k, this)).count();
    let there: Vec<usize> = (0..now.len()).filter(|&j| alike(&now[j], this)).collect();
    (there.len() == all).then(|| there[turn])
}

/// Takes each line with a hidden value from the line of the current text that reads the same.
fn by_line(text: &str, raw: &str, shown: &str) -> Option<String> {
    let raws: Vec<&str> = raw.lines().collect();
    let showns: Vec<&str> = shown.lines().collect();
    if raws.len() != showns.len() {
        return None;
    }
    let mut found = false;
    let kept: Vec<&str> = text.split('\n').collect();
    let out: Vec<&str> = (kept.iter().enumerate())
        .map(|(i, line)| {
            if !line.contains(MASK) {
                return *line;
            }
            match counterpart(&kept, i, &showns, |a, b| a.trim() == b.trim()) {
                // The line it hides the value of, unless the lines don't pair up after all.
                Some(j) if hides(showns[j], raws[j]) => {
                    found = true;
                    raws[j]
                }
                _ => line,
            }
        })
        .collect();
    found.then(|| out.join("\n"))
}

/// Whether shown is raw with something hidden: the text around the hidden value is the same.
fn hides(shown: &str, raw: &str) -> bool {
    let before = shown.split(MASK).next().unwrap_or_default();
    let after = shown.rsplit(MASK).next().unwrap_or_default();
    raw.len() >= before.len() + after.len() && raw.starts_with(before) && raw.ends_with(after)
}

/// One field that differs between two versions, as text.
#[derive(Debug, Serialize, PartialEq)]
pub struct Change {
    pub field: &'static str,
    pub before: String,
    pub after: String,
}

/// The most of a field a change shows.
const SHOWN: usize = 20_000;

/// What differs between two snapshots, in the order of [FIELDS].
pub fn changes(old: &Value, new: &Value) -> Vec<Change> {
    changes_in(&FIELDS, old, new)
}

/// The same for the fields of another kind of document.
pub fn changes_in(fields: &[(&str, &'static str)], old: &Value, new: &Value) -> Vec<Change> {
    let mut out: Vec<Change> = fields
        .iter()
        .filter_map(|(key, label)| {
            let (before, after) = (text(key, &old[key]), text(key, &new[key]));
            let same = before == after && (*key != "bodyFile" || old[key] == new[key]);
            (!same).then(|| Change {
                field: label,
                before: cut(before),
                after: cut(after),
            })
        })
        .collect();
    if old["folder"] != new["folder"] {
        out.push(Change {
            field: "folder",
            before: old["folder"].as_str().unwrap_or_default().into(),
            after: new["folder"].as_str().unwrap_or_default().into(),
        });
    }
    out
}

fn cut(mut s: String) -> String {
    if s.len() > SHOWN {
        let mut end = SHOWN;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n… (cut)");
    }
    s
}

fn text(key: &str, v: &Value) -> String {
    match key {
        "params" | "headers" => rows(v, ": "),
        "variables" => variables(v),
        "formData" => rows(v, " = "),
        "bodyFile" => v["name"].as_str().unwrap_or_default().into(),
        "auth" => object(v.as_object()),
        "settings" => object(v.as_object()),
        "messages" => v
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|m| match (m["name"].as_str(), m["body"].as_str()) {
                        (Some(n), Some(d)) => format!("{n}: {d}"),
                        _ => m.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
        _ => v.as_str().unwrap_or_default().into(),
    }
}

/// Key and value rows, one a line; a row that is off says so.
fn rows(v: &Value, between: &str) -> String {
    let one = |r: &Value| {
        let key = r["key"].as_str().unwrap_or_default();
        let mut value = r["value"].as_str().unwrap_or_default();
        if value.starts_with(FILE_REF) {
            value = r["fileName"].as_str().unwrap_or("file");
        }
        let off = if r["enabled"] == Value::Bool(false) {
            " (off)"
        } else {
            ""
        };
        format!("{key}{between}{value}{off}")
    };
    v.as_array()
        .map(|a| a.iter().map(one).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

/// Variables, one a line. A secret's value and one a script sets are not kept.
fn variables(v: &Value) -> String {
    let one = |r: &Value| {
        let key = r["key"].as_str().unwrap_or_default();
        let off = if r["enabled"] == Value::Bool(false) {
            " (off)"
        } else {
            ""
        };
        match r["kind"].as_str() {
            Some("secret") => format!("{key} (secret){off}"),
            Some("script") => format!("{key} (set by script){off}"),
            _ => format!("{key} = {}{off}", r["value"].as_str().unwrap_or_default()),
        }
    };
    v.as_array()
        .map(|a| a.iter().map(one).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

fn object(m: Option<&Map<String, Value>>) -> String {
    m.map(|m| {
        m.iter()
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}: {s}"),
                v => format!("{k}: {v}"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn masker(secrets: &[&str]) -> Masker {
        Masker::new(&secrets.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn request() -> Value {
        json!({
            "name": "Get order", "method": "GET",
            "url": "https://api.test/orders?api_key=k-123456&page=2",
            "params": [],
            "headers": [
                {"key": "Authorization", "value": "Bearer abcdef123456", "enabled": true},
                {"key": "X-Trace", "value": "stored-secret-9", "enabled": true},
                {"key": "X-Token", "value": "{{token}}", "enabled": true}
            ],
            "bodyMode": "json", "body": "{\n  \"user\": \"a\",\n  \"password\": \"hunter2\"\n}",
            "auth": {"type": "basic", "username": "a", "password": "pw-raw-1"},
            "bodyFile": {"name": "f.bin", "data": "c2VjcmV0"},
            "settings": {"clientKey": "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----"}
        })
    }

    #[test]
    fn a_snapshot_holds_no_secret_and_a_restore_takes_them_from_the_request() {
        let m = masker(&["stored-secret-9"]);
        let (kept, files) = snapshot(&request(), &m);
        let s = kept.to_string();
        for secret in [
            "k-123456",
            "abcdef123456",
            "stored-secret-9",
            "hunter2",
            "pw-raw-1",
            "PRIVATE KEY",
            "c2VjcmV0",
        ] {
            assert!(!s.contains(secret), "{secret} in {s}");
        }
        assert!(s.contains("{{token}}") && s.contains("page=2"));
        assert_eq!(files.len(), 1);
        assert_eq!(file_refs(&kept).len(), 1);

        let (mut back, missing) = reveal(&kept, &request(), &m);
        put_files(&mut back, &files);
        assert_eq!(missing, Vec::<String>::new());
        assert_eq!(back, request());
    }

    #[test]
    fn a_restore_keeps_todays_secret_and_says_what_it_can_not_give_back() {
        let m = masker(&[]);
        let (kept, _) = snapshot(&request(), &m);
        let mut now = request();
        now["auth"]["password"] = json!("pw-new-2");
        now["headers"][0]["value"] = json!("Bearer zzzzzz999999");
        let (back, missing) = reveal(&kept, &now, &m);
        assert_eq!(back["auth"]["password"], "pw-new-2");
        assert_eq!(back["headers"][0]["value"], "Bearer zzzzzz999999");
        assert!(!missing.contains(&"authorization".to_string()));

        // A deleted request has nothing to take them from.
        let (back, missing) = reveal(&kept, &Value::Null, &m);
        assert!(!back.to_string().contains(MASK));
        assert_eq!(back["auth"]["password"], "");
        for f in ["URL", "headers", "body", "authorization", "settings"] {
            assert!(missing.contains(&f.to_string()), "{f} in {missing:?}");
        }
    }

    #[test]
    fn two_hidden_values_that_read_the_same_are_not_mixed_up() {
        let m = masker(&[]);
        let old = json!({
            "body": "{\n  \"password\": \"first-1\",\n  \"admin\": {\n    \"password\": \"second-2\"\n  }\n}",
            "headers": [
                {"key": "X-Api-Key", "value": "first-1", "enabled": true},
                {"key": "X-Api-Key", "value": "second-2", "enabled": true}
            ]
        });
        let kept = snapshot(&old, &m).0;
        let mut now = old.clone();
        now["body"] = json!(old["body"].as_str().unwrap().replace("admin", "root"));
        now["headers"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"key": "Accept", "value": "a/b", "enabled": true}));
        let (back, missing) = reveal(&kept, &now, &m);
        assert_eq!(back, old);
        assert_eq!(missing, Vec::<String>::new());

        // With one of them gone, nothing tells which it was.
        now["headers"].as_array_mut().unwrap().remove(1);
        let (back, missing) = reveal(&kept, &now, &m);
        assert!(!back["headers"].to_string().contains("second-2"), "{back}");
        assert_eq!(missing, ["headers"]);
    }

    #[test]
    fn a_message_is_shown_as_its_name_and_text() {
        let with = |body: &str| json!({"messages": [{"id": "m1", "name": "Hello", "body": body}]});
        let c = changes(&with("one"), &with("two"));
        assert_eq!(c.len(), 1);
        assert_eq!((&*c[0].before, &*c[0].after), ("Hello: one", "Hello: two"));
    }

    #[test]
    fn a_changed_secret_is_noticed_without_being_kept() {
        let m = masker(&[]);
        let mut new = request();
        new["auth"]["password"] = json!("other");
        let (a, b) = (snapshot(&request(), &m).0, snapshot(&new, &m).0);
        assert!(changes(&a, &b).is_empty());
        assert!(secrets_differ(&request(), &a, &new, &b));
        assert!(!secrets_differ(&request(), &a, &request(), &a));
    }

    #[test]
    fn changes_name_the_fields_and_show_both_sides() {
        let m = masker(&[]);
        let mut new = request();
        new["url"] = json!("https://api.test/v2/orders");
        new["headers"][2]["enabled"] = json!(false);
        let c = changes(&snapshot(&request(), &m).0, &snapshot(&new, &m).0);
        assert_eq!(
            c.iter().map(|c| c.field).collect::<Vec<_>>(),
            ["URL", "headers"]
        );
        assert_eq!(c[0].after, "https://api.test/v2/orders");
        assert!(c[1].after.ends_with("X-Token: {{token}} (off)"));
    }
}
