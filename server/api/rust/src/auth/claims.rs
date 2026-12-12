//! Claims of a signed-in person, and the role and group matching (internal/auth/claims.go).

use serde_json::{Map, Value};

/// The person who signed in, whatever the provider.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Claims {
    /// "<provider id>:<the provider's user id>", so ids from different providers never collide.
    pub subject: String,
    pub email: String,
    pub name: String,
    pub username: String,
    pub given_name: String,
    pub family_name: String,
    pub roles: Vec<String>,
    pub groups: Vec<String>,
    /// The provider vouched for the email (an email_verified claim, GitHub's
    /// verified primary email, a SAML IdP or provider marked TRUST_EMAIL, or a
    /// clicked email link).
    pub email_verified: bool,
}

/// The string values at the claim paths ("groups", "realm_access.roles") that
/// exist, as one de-duplicated list. A claim may be a list of strings or a
/// single string. Never None: no claim gives an empty list.
pub fn claim_strings(claims: &Map<String, Value>, paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |s: &str, out: &mut Vec<String>| {
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    };
    for path in paths {
        let mut v: Option<&Value> = None;
        let mut cur: Option<&Map<String, Value>> = Some(claims);
        for part in path.split('.') {
            v = cur.and_then(|m| m.get(part));
            cur = v.and_then(Value::as_object);
        }
        match v {
            Some(Value::String(s)) => add(s, &mut out),
            Some(Value::Array(items)) => {
                for e in items {
                    if let Value::String(s) = e {
                        add(s, &mut out);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether any of the person's roles or groups is in `wanted`. A group path such
/// as "/engineering/requara-admin" also matches by its last segment.
pub fn matches(values: &[String], wanted: &[String]) -> bool {
    values.iter().any(|v| {
        let last = v.rsplit('/').next().unwrap_or(v);
        wanted.iter().any(|w| fold_eq(v, w) || fold_eq(last, w))
    })
}

/// strings.EqualFold: equal under Unicode simple case folding.
pub fn fold_eq(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}
#[cfg(test)]
mod tests {
    //! The cases of internal/auth/claims_test.go, under the same names.
    use super::*;
    use serde_json::json;

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn claim_strings_reads_lists_strings_and_nested_paths() {
        let claims = json!({
            "groups": ["/engineering/requara-admin", "payments"],
            "roles": "api-designer",
            "realm_access": {"roles": ["offline_access", "api-designer"]}
        });
        let m = claims.as_object().unwrap();
        assert_eq!(
            claim_strings(m, &strs(&["roles", "realm_access.roles", "missing.path"])),
            ["api-designer", "offline_access"]
        );
        assert_eq!(claim_strings(m, &strs(&["groups"])).len(), 2);
        assert_eq!(
            claim_strings(&Map::new(), &strs(&["groups"])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn matches_by_last_segment_and_case() {
        let cases = [
            (
                vec!["/engineering/requara-admin"],
                vec!["requara-admin"],
                true,
            ),
            (vec!["Requara-Admin"], vec!["requara-admin"], true),
            (
                vec!["7f3c2e9a-group-object-id"],
                vec!["7f3c2e9a-group-object-id"],
                true,
            ),
            (vec!["payments"], vec!["requara-admin"], false),
            (vec![], vec!["requara-admin"], false),
        ];
        for (values, wanted, want) in cases {
            assert_eq!(
                matches(&strs(&values), &strs(&wanted)),
                want,
                "{values:?} {wanted:?}"
            );
        }
    }
}
