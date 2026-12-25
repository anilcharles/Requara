//! What an update from an API's OpenAPI file does to the draft: a three-way merge of the document
//! last taken from the file (base), the draft (ours) and the file as it is now (theirs). Edits made
//! in Requara stay where the file didn't change the same thing; where it did, the file wins and the
//! place is named, so it is seen before the update is applied.

use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{
    core,
    spec::{self, Change, Spec},
};

/// Names what a check saw, so that only that is applied.
pub fn token(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_le_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
}

/// What applying the file would do.
pub struct Plan {
    /// The draft after the update.
    pub merged: Value,
    /// Edits made in Requara that the update replaces, in words.
    pub overwritten: Vec<String>,
    /// False when nothing was ever taken from a file, so edits can't be told apart.
    pub edits_known: bool,
}

/// A place where the draft after the update differs from the draft now.
#[derive(Debug, Serialize, PartialEq)]
pub struct Place {
    pub kind: &'static str,
    pub text: String,
}

pub fn plan(base: Option<&Value>, ours: &Value, theirs: &Value) -> Plan {
    let Some(base) = base else {
        return Plan {
            merged: theirs.clone(),
            overwritten: vec![],
            edits_known: false,
        };
    };
    let mut ours_edited = ours.clone();
    let mut overwritten = vec![];
    request_bodies(base, &mut ours_edited, theirs, &mut overwritten);
    let merged = merge(
        Some(base),
        Some(&ours_edited),
        Some(theirs),
        &mut vec![],
        &mut overwritten,
    )
    .unwrap_or_else(|| theirs.clone());
    // Edits that no longer fit the file (a part they use is gone) give way to it.
    if spec::validate_spec(&Spec::new(merged.clone())).is_err() {
        return Plan {
            merged: theirs.clone(),
            overwritten: places(base, ours).into_iter().map(|p| p.text).collect(),
            edits_known: true,
        };
    }
    Plan {
        merged,
        overwritten,
        edits_known: true,
    }
}

/// Saving an endpoint in Design writes its whole request body again, inline, from the fields on
/// screen. A body whose fields are the file's is therefore not an edit; one whose fields were
/// edited, and which the file changed too (perhaps in a shared schema), is replaced.
fn request_bodies(base: &Value, ours: &mut Value, theirs: &Value, overwritten: &mut Vec<String>) {
    let spec_of = |v: &Value| Spec::new(v.clone());
    let (b, o, t) = (spec_of(base), spec_of(ours), spec_of(theirs));
    for op in spec::operations(&o) {
        let fields = |doc: &Spec| {
            core::operation_detail(doc, None, &op.key)
                .ok()
                .map(|d| d["fields"].clone())
        };
        let (Some(fb), Some(fo)) = (fields(&b), fields(&o)) else {
            continue;
        };
        let ft = fields(&t);
        let path = ["paths", &op.path, &op.method.to_lowercase()];
        let body = |v: &Value| {
            let op = path.iter().try_fold(v, |v, k| v.get(k));
            op.and_then(|op| op.get("requestBody")).cloned()
        };
        let (was, file) = (body(base), body(theirs));
        let edited = fo != fb;
        let file_changed = ft.as_ref().is_some_and(|ft| *ft != fb);
        let replaced = edited && file_changed && ft.as_ref() != Some(&fo);
        // An edited body stays for the merge to weigh; so does one the file left alone, which
        // keeps the draft as it is when there is nothing new.
        if (edited && !replaced) || (!edited && !file_changed && file == was) {
            continue;
        }
        let now = path.iter().try_fold(&mut *ours, |v, k| v.get_mut(k));
        let Some(now) = now.and_then(Value::as_object_mut) else {
            continue;
        };
        if replaced && now.get("requestBody") != was.as_ref() {
            overwritten.push(format!("{}: request body", op.key));
        }
        match was {
            Some(was) => now.insert("requestBody".into(), was),
            None => now.remove("requestBody"),
        };
    }
}

fn merge(
    base: Option<&Value>,
    ours: Option<&Value>,
    theirs: Option<&Value>,
    path: &mut Vec<String>,
    overwritten: &mut Vec<String>,
) -> Option<Value> {
    if ours == theirs || theirs == base {
        return ours.cloned();
    }
    if ours == base {
        return theirs.cloned();
    }
    // Publishing writes the version into the draft, so the file's wins without a word.
    if path.len() == 2 && path[0] == "info" && path[1] == "version" {
        return theirs.cloned();
    }
    if let (Some(Value::Object(o)), Some(Value::Object(t))) = (ours, theirs) {
        let empty = Map::new();
        let b = base.and_then(Value::as_object).unwrap_or(&empty);
        let mut keys: Vec<&String> = o.keys().chain(t.keys()).collect();
        keys.sort();
        keys.dedup();
        let mut out = Map::new();
        for k in keys {
            path.push(k.clone());
            if let Some(v) = merge(b.get(k), o.get(k), t.get(k), path, overwritten) {
                out.insert(k.clone(), v);
            }
            path.pop();
        }
        return Some(Value::Object(out));
    }
    overwritten.push(describe(path));
    theirs.cloned()
}

/// The differences to show: what the change list of publishing says, then what it passes over,
/// such as a new summary or description.
pub fn listed(mut changes: Vec<Change>, places: Vec<Place>) -> Vec<Change> {
    let told: Vec<String> = changes.iter().map(|c| c.operation.clone()).collect();
    for p in places {
        let words = [": summary", ": description", ".description", ".summary"];
        let covered = told.iter().any(|op| {
            let rest = p.text.strip_prefix(op.as_str());
            // "/a", a whole path added or removed, is told by its endpoints.
            let path_of = op.split_once(' ').is_some_and(|(_, path)| path == p.text);
            !op.is_empty() && (path_of || rest.is_some_and(|r| r.is_empty() || r.starts_with(':')))
        });
        if !covered || words.iter().any(|w| p.text.ends_with(w)) {
            changes.push(Change {
                kind: p.kind.into(),
                text: p.text,
                operation: String::new(),
                breaking: false,
            });
        }
    }
    changes
}

/// Where the draft differs from what is published. The version isn't an edit: publishing asks for
/// it and writes it.
pub fn unpublished(live: &Value, draft: &Value) -> Vec<Place> {
    let mut all = places(live, draft);
    all.retain(|p| p.text != "API details: version");
    all
}

/// Where the two documents differ.
pub fn places(from: &Value, to: &Value) -> Vec<Place> {
    let mut out = vec![];
    walk(Some(from), Some(to), &mut vec![], &mut out);
    out
}

fn walk(from: Option<&Value>, to: Option<&Value>, path: &mut Vec<String>, out: &mut Vec<Place>) {
    if from == to {
        return;
    }
    // Saving an endpoint writes the description it doesn't have as an empty one.
    let empty = |v: Option<&Value>| v.is_none_or(|v| v == "");
    if empty(from) && empty(to) {
        return;
    }
    let kind = match (from, to) {
        (None, _) => "added",
        (_, None) => "removed",
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                path.push(k.clone());
                walk(a.get(k), b.get(k), path, out);
                path.pop();
            }
            return;
        }
        _ => "changed",
    };
    out.push(Place {
        kind,
        text: describe(path),
    });
}

/// "GET /pets: summary", "Schema Pet: properties.name".
fn describe(path: &[String]) -> String {
    const METHODS: [&str; 9] = [
        "get", "put", "post", "delete", "options", "head", "patch", "trace", "connect",
    ];
    let p: Vec<&str> = path.iter().map(String::as_str).collect();
    let (head, rest) = match p.as_slice() {
        ["paths", path, method, rest @ ..] if METHODS.contains(method) => {
            (format!("{} {path}", method.to_uppercase()), rest)
        }
        ["paths", path, rest @ ..] => (path.to_string(), rest),
        ["components", "schemas", name, rest @ ..] => (format!("Schema {name}"), rest),
        ["components", kind, name, rest @ ..] => (format!("{kind} {name}"), rest),
        ["info", rest @ ..] => ("API details".to_string(), rest),
        [first, rest @ ..] => (first.to_string(), rest),
        [] => ("The document".to_string(), &[][..]),
    };
    if rest.is_empty() {
        head
    } else {
        format!("{head}: {}", rest.join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(summary: &str, description: &str) -> Value {
        json!({"openapi": "3.0.3", "info": {"title": "T", "version": "1"}, "paths": {"/a": {"get": {
            "summary": summary, "description": description, "responses": {"200": {"description": "ok"}}}}}})
    }

    #[test]
    fn edits_stay_where_the_file_did_not_change_them() {
        let p = plan(Some(&doc("a", "b")), &doc("mine", "b"), &doc("a", "new"));
        assert_eq!(p.merged, doc("mine", "new"));
        assert!(p.overwritten.is_empty());
    }

    #[test]
    fn the_file_wins_and_the_edit_is_named() {
        let p = plan(Some(&doc("a", "b")), &doc("mine", "b"), &doc("theirs", "b"));
        assert_eq!(p.merged, doc("theirs", "b"));
        assert_eq!(p.overwritten, ["GET /a: summary"]);
    }

    #[test]
    fn text_the_change_list_passes_over_is_listed() {
        let added = Change {
            kind: "added".into(),
            text: "added a field".into(),
            operation: "GET /a".into(),
            breaking: false,
        };
        let place = |text: &str| Place {
            kind: "changed",
            text: text.into(),
        };
        let places = vec![
            place("GET /a: requestBody"),
            place("GET /a: summary"),
            place("GET /ab: tags"),
            place("/a"),
        ];
        let texts: Vec<String> = listed(vec![added], places)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(texts, ["added a field", "GET /a: summary", "GET /ab: tags"]);
    }

    #[test]
    fn a_new_version_number_alone_is_nothing_to_publish() {
        let mut draft = doc("a", "b");
        draft["info"]["version"] = json!("2");
        assert_eq!(unpublished(&doc("a", "b"), &draft), []);
        draft["paths"]["/a"]["get"]["operationId"] = json!("");
        assert_eq!(unpublished(&doc("a", "b"), &draft), []);
        draft["paths"]["/a"]["get"]["summary"] = json!("new");
        let texts: Vec<String> = unpublished(&doc("a", "b"), &draft)
            .into_iter()
            .map(|p| p.text)
            .collect();
        assert_eq!(texts, ["GET /a: summary"]);
    }

    #[test]
    fn without_a_base_the_file_is_taken() {
        let p = plan(None, &doc("mine", "b"), &doc("a", "b"));
        assert_eq!((p.merged, p.edits_known), (doc("a", "b"), false));
        assert_eq!(
            places(&doc("mine", "b"), &doc("a", "b")),
            [Place {
                kind: "changed",
                text: "GET /a: summary".into()
            }]
        );
    }
}
