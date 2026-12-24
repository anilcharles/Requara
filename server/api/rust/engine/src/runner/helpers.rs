//! {{variables}} in a request, as the Go runner fills them in (runner.go, Substitute).

use std::{collections::HashMap, sync::LazyLock};

use regex::{Captures, Regex};

/// The read limit for a response body (Go maxBody): 10 MB.
pub const MAX_BODY: usize = 10 << 20;

/// What a secret is replaced with in output (the same eight bullets as Go).
pub const MASK: &str = "••••••••";

/// Go's \s is [\t\n\f\r ]; the class is spelled out so Unicode spaces don't match.
static VAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{\{[\t\n\x0C\r ]*([$A-Za-z0-9_.\-]+)[\t\n\x0C\r ]*\}\}")
        .expect("variable pattern")
});

/// Replaces {{name}} with vars[name]. {{$uuid}}, {{$guid}}, {{$timestamp}} and
/// {{$isoTimestamp}} are built in. A name with no value stays as written.
pub fn substitute(s: &str, vars: &HashMap<String, String>) -> String {
    VAR_RE
        .replace_all(s, |caps: &Captures| {
            if let Some(v) = builtin(&caps[1]) {
                return v;
            }
            match vars.get(&caps[1]) {
                Some(v) => v.clone(),
                None => caps[0].to_string(),
            }
        })
        .into_owned()
}

fn builtin(name: &str) -> Option<String> {
    match name {
        "$uuid" | "$guid" => Some(
            uuid::Builder::from_random_bytes(rand::random())
                .into_uuid()
                .to_string(),
        ),
        "$timestamp" => Some(crate::clock::now().timestamp().to_string()),
        "$isoTimestamp" => {
            Some(crate::clock::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        }
        _ => None,
    }
}
