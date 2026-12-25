//! What a run prints: the summary for a terminal, JUnit XML for CI, or JSON.

use std::fmt::Write;

use crate::client::{Result, wrong_type};
use crate::json::{Value, object};

/// The server's answer to a run, checked to be one.
pub struct Run(Value);

impl Run {
    pub fn new(v: Value) -> Result<Self> {
        match v {
            Value::Obj(_) => Ok(Self(v)),
            // Nothing says how the run went, so it isn't a pass.
            Value::Null => Err("the server answered without the results of the run".into()),
            v => Err(wrong_type(&v, "main.runResponse")),
        }
    }

    pub fn failed(&self) -> bool {
        self.0.int("failed") > 0 || self.0.int("errors") > 0
    }

    pub fn cli(&self) -> String {
        let mut w = String::new();
        let iterations = self.0.items("iterations");
        for it in iterations {
            if iterations.len() > 1 {
                let _ = writeln!(w, "\nIteration {}", it.int("iteration"));
            }
            for r in it.items("results") {
                let passed = no_error(r) && r.items("tests").iter().all(|t| t.flag("pass"));
                let _ = writeln!(
                    w,
                    "{} {} {}  {}  {}ms",
                    if passed { "✓" } else { "✗" },
                    r.text("method"),
                    r.text("name"),
                    r.int("status"),
                    r.int("durationMs")
                );
                if !r.text("error").is_empty() {
                    let _ = writeln!(w, "    error: {}", r.text("error"));
                }
                for t in r.items("tests") {
                    let _ = if t.flag("pass") {
                        writeln!(w, "    ✓ {}", t.text("name"))
                    } else {
                        writeln!(w, "    ✗ {}: {}", t.text("name"), t.text("error"))
                    };
                }
            }
        }
        let _ = writeln!(
            w,
            "\n{} passed, {} failed, {} errors in {:.1}s",
            self.0.int("passed"),
            self.0.int("failed"),
            self.0.int("errors"),
            seconds(&self.0)
        );
        w
    }

    pub fn json(&self) -> String {
        let run = &self.0;
        let iterations = array(run, "iterations", |it| {
            object([
                ("iteration", it.int("iteration").into()),
                ("data", it.get("data").cloned().unwrap_or_default()),
                (
                    "results",
                    array(it, "results", |r| {
                        object([
                            ("name", r.text("name").into()),
                            ("method", r.text("method").into()),
                            ("url", r.text("url").into()),
                            ("status", r.int("status").into()),
                            ("durationMs", r.int("durationMs").into()),
                            ("error", r.text("error").into()),
                            (
                                "tests",
                                array(r, "tests", |t| {
                                    object([
                                        ("name", t.text("name").into()),
                                        ("pass", Value::Bool(t.flag("pass"))),
                                        ("error", t.text("error").into()),
                                    ])
                                }),
                            ),
                        ])
                    }),
                ),
            ])
        });
        let out = object([
            ("iterations", iterations),
            ("passed", run.int("passed").into()),
            ("failed", run.int("failed").into()),
            ("errors", run.int("errors").into()),
            ("durationMs", run.int("durationMs").into()),
        ]);
        out.indented() + "\n"
    }

    /// One test suite per request, as Newman writes them.
    pub fn junit(&self, name: &str) -> String {
        let iterations = self.0.items("iterations");
        let mut suites = String::new();
        for it in iterations {
            for r in it.items("results") {
                let mut suite = format!("{name} › {}", r.text("name"));
                if iterations.len() > 1 {
                    let _ = write!(suite, " (iteration {})", it.int("iteration"));
                }
                let mut cases = String::new();
                let (mut tests, mut failures, mut errors) = (0, 0, 0);
                if !no_error(r) {
                    tests += 1;
                    errors += 1;
                    let title = format!("{} {}", r.text("method"), r.text("name"));
                    let why = ("error", r.text("error"), r.text("url"));
                    case(&mut cases, &title, name, Some(why));
                }
                for t in r.items("tests") {
                    tests += 1;
                    let why = ("failure", t.text("error"), t.text("error"));
                    let failure = (!t.flag("pass")).then_some(why);
                    failures += i32::from(failure.is_some());
                    case(&mut cases, t.text("name"), r.text("name"), failure);
                }
                if !cases.is_empty() {
                    cases.push_str("\n  ");
                }
                let _ = write!(
                    suites,
                    "\n  <testsuite name=\"{}\" tests=\"{tests}\" failures=\"{failures}\" \
                     errors=\"{errors}\" time=\"{}\">{cases}</testsuite>",
                    escape(&suite),
                    go_float(seconds(r))
                );
            }
        }
        if !suites.is_empty() {
            suites.push('\n');
        }
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites>{suites}</testsuites>\n")
    }
}

fn case(out: &mut String, name: &str, class: &str, problem: Option<(&str, &str, &str)>) {
    let _ = write!(
        out,
        "\n    <testcase name=\"{}\" classname=\"{}\" time=\"0\">",
        escape(name),
        escape(class)
    );
    if let Some((tag, message, text)) = problem {
        let _ = write!(
            out,
            "\n      <{tag} message=\"{}\">{}</{tag}>\n    ",
            escape(message),
            escape(text)
        );
    }
    out.push_str("</testcase>");
}

/// The request was answered.
fn no_error(r: &Value) -> bool {
    r.text("error").is_empty() && r.int("status") != 0
}

fn seconds(v: &Value) -> f64 {
    v.int("durationMs") as f64 / 1000.0
}

/// An array field, each item rewritten; a missing one stays null.
fn array(v: &Value, key: &str, item: impl Fn(&Value) -> Value) -> Value {
    match v.get(key) {
        Some(Value::Arr(items)) => Value::Arr(items.iter().map(item).collect()),
        _ => Value::Null,
    }
}

/// strconv's shortest form, as encoding/xml writes a float64.
fn go_float(f: f64) -> String {
    if f.abs() >= 1e6 {
        let s = format!("{f:e}");
        let (digits, exp) = s.split_once('e').unwrap_or((&s, "0"));
        return format!("{digits}e+{exp:0>2}");
    }
    f.to_string()
}

/// encoding/xml's escaping.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#x9;"),
            '\r' => out.push_str("&#xD;"),
            '\n' => out.push_str("&#xA;"),
            // Not allowed in XML.
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_prints_as_gos() {
        for (f, want) in [
            (0.0, "0"),
            (0.003, "0.003"),
            (12.0, "12"),
            (999999.5, "999999.5"),
            (1234567.5, "1.2345675e+06"),
        ] {
            assert_eq!(go_float(f), want);
        }
    }
}
