//! The JavaScript a run executes: the prelude with the input in it, then the
//! script, then the report of its results (sandbox.go, buildCode).

use super::gojson::to_go_json;
use super::types::{Input, MAX_SUB_REQUESTS};

/// The prelude, byte for byte as sandbox.go has it (fixtures/sandbox/prelude.js).
pub const PRELUDE: &str = include_str!("../../../fixtures/sandbox/prelude.js");

/// The code for one run of script with input.
pub fn build_code(script: &str, input: &Input) -> String {
    let raw = to_go_json(input);
    let lit = to_go_json(&raw); // a JS string literal holding the JSON
    let pre = PRELUDE.replace("__MAX_SUB__", &MAX_SUB_REQUESTS.to_string());
    let mut code = pre.replacen("__INPUT__", &lit, 1);
    code.push_str("\ntry { (function () {\n");
    code.push_str(script);
    code.push_str("\n})(); } catch (e) { if (e !== __PENDING) __out.error = String((e && e.message) || e); }\n");
    code.push_str("Object.keys(tests).forEach((k) => __out.tests.push({ name: k, pass: !!tests[k], ms: 0, error: tests[k] ? undefined : \"failed\" }));\nJSON.stringify(__out);");
    code
}
