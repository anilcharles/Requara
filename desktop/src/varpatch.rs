//! What the Environments page sends when you save: only the variables you
//! changed, as a `PATCH /api/environments/{id}/variables` body. Variables you
//! didn't touch aren't sent, so someone else's edits to them, saved meanwhile,
//! stay. The same rules as the web's `server/web/src/pages/variablesPatch.ts`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::api::Variable;

/// A row of the variables table as it is now. `id` is the variable it was
/// loaded from (none for a row added since). For a secret, `value` is what
/// was typed: empty leaves a stored secret as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct VarEdit {
    pub id: Option<String>,
    pub key: String,
    pub value: String,
    /// default | secret | script
    pub kind: String,
    pub enabled: bool,
}

/// The body of `PATCH /api/environments/{id}/variables`; empty parts are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VariablesPatch {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub script: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rename: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub enabled: BTreeMap<String, bool>,
    /// Every key in `set`, `secrets` and `script`, in table order, so the
    /// server appends new variables in the order they were typed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

impl VariablesPatch {
    /// Nothing changed: nothing to send.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn kind_of(k: &str) -> &str {
    if k.is_empty() { "default" } else { k }
}

/// The patch that turns `base` (the list the rows were loaded from) into
/// `rows`. Rows are matched to `base` by id; a row without one is new. A row
/// whose key is cleared is removed, and a new row without a key is left out.
/// Two rows with the same key are an error.
pub fn variables_patch(base: &[Variable], rows: &[VarEdit]) -> Result<VariablesPatch, String> {
    let mut p = VariablesPatch::default();
    let by_id: HashMap<&str, &Variable> = base
        .iter()
        .filter_map(|v| v.id.as_deref().map(|id| (id, v)))
        .collect();
    let mut kept = HashSet::new();
    let mut keys = HashSet::new();
    for r in rows {
        let key = r.key.trim();
        let old = r.id.as_deref().and_then(|id| by_id.get(id).copied());
        if let Some(o) = old {
            kept.insert(o.id.as_deref().unwrap_or_default());
        }
        if key.is_empty() {
            if let Some(o) = old {
                p.remove.push(o.key.clone());
            }
            continue;
        }
        if !keys.insert(key) {
            return Err(format!("Variable {key} appears twice"));
        }
        if let Some(o) = old
            && key != o.key
        {
            p.rename.insert(o.key.clone(), key.to_string());
        }
        let kind = kind_of(&r.kind);
        let old_kind = old.map(|o| kind_of(&o.kind));
        if kind == "secret" {
            // A stored secret left as it is isn't sent; a new value, or a
            // variable that just became a secret, is.
            if !r.value.is_empty() || old_kind != Some("secret") {
                p.secrets.insert(key.to_string(), r.value.clone());
            }
        } else if old.is_none_or(|o| old_kind != Some(kind) || o.value != r.value) {
            let group = if kind == "script" {
                &mut p.script
            } else {
                &mut p.set
            };
            group.insert(key.to_string(), r.value.clone());
        }
        // A new variable starts enabled.
        if old.map_or(!r.enabled, |o| o.enabled != r.enabled) {
            p.enabled.insert(key.to_string(), r.enabled);
        }
    }
    for v in base {
        if let Some(id) = v.id.as_deref()
            && !kept.contains(id)
        {
            p.remove.push(v.key.clone());
        }
    }
    // Rows are walked in table order; list the keys being set, as they appear.
    for r in rows {
        let key = r.key.trim();
        if p.set.contains_key(key) || p.secrets.contains_key(key) || p.script.contains_key(key) {
            p.order.push(key.to_string());
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(id: &str, key: &str, value: &str, kind: &str, enabled: bool) -> Variable {
        Variable {
            id: Some(id.into()),
            key: key.into(),
            value: value.into(),
            kind: kind.into(),
            enabled,
            has_value: kind == "secret",
        }
    }

    /// The row a variable loads as: a secret's value starts empty.
    fn row(v: &Variable) -> VarEdit {
        VarEdit {
            id: v.id.clone(),
            key: v.key.clone(),
            value: if v.kind == "secret" {
                String::new()
            } else {
                v.value.clone()
            },
            kind: v.kind.clone(),
            enabled: v.enabled,
        }
    }

    fn new_row(key: &str, value: &str, kind: &str) -> VarEdit {
        VarEdit {
            id: None,
            key: key.into(),
            value: value.into(),
            kind: kind.into(),
            enabled: true,
        }
    }

    fn base() -> Vec<Variable> {
        vec![
            var("1", "host", "a.example", "default", true),
            var("2", "token", "", "secret", true),
            var("3", "id", "7", "script", false),
        ]
    }

    fn json(p: &VariablesPatch) -> serde_json::Value {
        serde_json::to_value(p).unwrap()
    }

    #[test]
    fn untouched_rows_send_nothing() {
        let b = base();
        let rows: Vec<_> = b.iter().map(row).collect();
        let p = variables_patch(&b, &rows).unwrap();
        assert!(p.is_empty());
        assert_eq!(json(&p), serde_json::json!({}));
        // Nor does a blank new row (the table's last one).
        let mut rows = rows;
        rows.push(new_row("  ", "", "default"));
        assert!(variables_patch(&b, &rows).unwrap().is_empty());
    }

    #[test]
    fn only_the_changed_value_is_sent() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[0].value = "b.example".into();
        rows[2].value = "8".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"set": {"host": "b.example"}, "script": {"id": "8"}, "order": ["host", "id"]})
        );
    }

    #[test]
    fn stored_secret_is_only_resent_with_a_new_value() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        assert!(variables_patch(&b, &rows).unwrap().is_empty());
        rows[1].value = "s3cret".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"secrets": {"token": "s3cret"}, "order": ["token"]})
        );
    }

    #[test]
    fn kind_changes_go_to_the_new_group() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        // default -> secret, typed nothing: sent so the kind changes (the server
        // stores it as a secret with no value set, as for the web).
        rows[0].kind = "secret".into();
        rows[0].value = String::new();
        // secret -> default with the same (empty) value.
        rows[1].kind = "default".into();
        // script -> default, value unchanged.
        rows[2].kind = "default".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"secrets": {"host": ""}, "set": {"token": "", "id": "7"}, "order": ["host", "token", "id"]})
        );
    }

    #[test]
    fn renames_keep_the_value_out_unless_it_changed() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[0].key = "base".into();
        rows[1].key = "auth".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"rename": {"host": "base", "token": "auth"}})
        );
        rows[0].value = "c.example".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"rename": {"host": "base", "token": "auth"}, "set": {"base": "c.example"}, "order": ["base"]})
        );
    }

    #[test]
    fn swapping_two_names_is_two_renames() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[0].key = "id".into();
        rows[2].key = "host".into();
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"rename": {"host": "id", "id": "host"}})
        );
    }

    #[test]
    fn removed_and_cleared_rows_are_removed() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows.remove(2); // deleted with the trash button
        rows[0].key = " ".into(); // name cleared
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"remove": ["host", "id"]})
        );
    }

    #[test]
    fn enabled_flips_are_sent() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[0].enabled = false;
        rows[2].enabled = true;
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"enabled": {"host": false, "id": true}})
        );
    }

    #[test]
    fn new_rows_are_set_and_only_a_disabled_one_sends_enabled() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows.push(new_row(" region ", "eu", "default"));
        rows.push(new_row("key", "k", "secret"));
        let mut off = new_row("step", "1", "script");
        off.enabled = false;
        rows.push(off);
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({
                "set": {"region": "eu"},
                "secrets": {"key": "k"},
                "script": {"step": "1"},
                "enabled": {"step": false},
                "order": ["region", "key", "step"],
            })
        );
    }

    #[test]
    fn duplicate_keys_are_refused() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows.push(new_row("host", "x", "default"));
        assert_eq!(
            variables_patch(&b, &rows),
            Err("Variable host appears twice".into())
        );
        // Also after a rename onto a name another row has.
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[2].key = "host ".into();
        assert!(variables_patch(&b, &rows).is_err());
    }

    #[test]
    fn a_key_freed_by_a_rename_can_be_reused() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows[0].key = "origin".into();
        rows.push(new_row("host", "new.example", "default"));
        assert_eq!(
            json(&variables_patch(&b, &rows).unwrap()),
            serde_json::json!({"rename": {"host": "origin"}, "set": {"host": "new.example"}, "order": ["host"]})
        );
    }

    #[test]
    fn order_follows_the_table_not_the_alphabet() {
        let b = base();
        let mut rows: Vec<_> = b.iter().map(row).collect();
        rows.push(new_row("zeta", "1", "default"));
        rows.push(new_row("alpha", "2", "secret"));
        rows.push(new_row("mid", "3", "default"));
        let p = variables_patch(&b, &rows).unwrap();
        assert_eq!(p.order, vec!["zeta", "alpha", "mid"]);
    }
}
