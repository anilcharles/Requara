//! Scripts written for Bruno or Insomnia, in Requara's terms. Requara runs Postman's `pm` API
//! with `test` and `expect`; Insomnia's `insomnia` object is the same API by another name, and
//! the everyday calls of Bruno's `bru`, `req` and `res` have equivalents. A script that still
//! uses something of theirs afterwards is kept, and said to need a look.

use std::sync::LazyLock;

use regex::Regex;

/// What is rewritten, in order. The patterns match calls on the names Bruno gives a script.
static BRUNO: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"\bbru\.setEnvVar\(", "pm.environment.set("),
        (r"\bbru\.getEnvVar\(", "pm.environment.get("),
        (r"\bbru\.hasEnvVar\(", "pm.environment.has("),
        (r"\bbru\.deleteEnvVar\(", "pm.environment.unset("),
        (r"\bbru\.setGlobalEnvVar\(", "pm.globals.set("),
        (r"\bbru\.getGlobalEnvVar\(", "pm.globals.get("),
        (r"\bbru\.setVar\(", "pm.variables.set("),
        (r"\bbru\.getVar\(", "pm.variables.get("),
        (r"\bbru\.hasVar\(", "pm.variables.has("),
        (r"\bbru\.getCollectionVar\(", "pm.collectionVariables.get("),
        (r"\bbru\.getRequestVar\(", "pm.variables.get("),
        (r"\bbru\.getFolderVar\(", "pm.variables.get("),
        (r"\bbru\.interpolate\(", "pm.variables.replaceIn("),
        (r"\bres\.getStatus\(\)", "res.status"),
        (r"\bres\.getBody\(\)", "pm.response.json()"),
        (r"\bres\.getHeader\(", "pm.response.headers.get("),
        (r"\bres\.getResponseTime\(\)", "res.time"),
        (r"\bres\.responseTime\b", "res.time"),
        (r"\bres\.headers\[([^\]]+)\]", "pm.response.headers.get($1)"),
        (r"\bres\.body\b", "pm.response.json()"),
        (r"\breq\.getUrl\(\)", "req.url"),
        (r"\breq\.getMethod\(\)", "req.method"),
        (r"\breq\.getBody\(\)", "req.body"),
        (r"\breq\.getHeader\(", "pm.request.headers.get("),
        (
            r"\breq\.setHeader\(\s*([^,()]+?)\s*,\s*([^;\n]+)\)",
            "pm.request.headers.upsert({ key: $1, value: $2 })",
        ),
        (r"\breq\.deleteHeader\(", "pm.request.headers.remove("),
        (r"\breq\.setUrl\(([^;\n]+)\)", "req.url = $1"),
        (r"\breq\.setMethod\(([^;\n]+)\)", "req.method = $1"),
    ]
    .into_iter()
    .map(|(from, to)| (Regex::new(from).expect("script pattern"), to))
    .collect()
});

/// What Requara's scripts don't have.
static UNKNOWN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bbru\.|\brequire\(|\b(req|res)\.(set|get)[A-Z]\w*\(|\bawait\b|\bpm\.(vault|cookies|execution|visualizer)\b",
    )
    .expect("script pattern")
});

/// A Bruno script for Requara.
pub(super) fn from_bruno(script: &str) -> String {
    let mut out = script.to_string();
    for (from, to) in BRUNO.iter() {
        if from.is_match(&out) {
            out = from.replace_all(&out, *to).into_owned();
        }
    }
    out
}

/// An Insomnia script for Requara.
pub(super) fn from_insomnia(script: &str) -> String {
    static INSOMNIA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\binsomnia\.").expect("script pattern"));
    INSOMNIA.replace_all(script, "pm.").into_owned()
}

/// Whether a rewritten script still uses something Requara doesn't have.
pub(super) fn needs_a_look(script: &str) -> bool {
    UNKNOWN.is_match(script)
}
