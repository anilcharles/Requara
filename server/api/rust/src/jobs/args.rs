//! The arguments of each job kind, with the JSON the Go server stores (the same field names).
//! The kind names are stored with the job: changing one strands the jobs already queued.

use serde::{Deserialize, Serialize};

pub const KIND_EMAIL: &str = "email";
pub const KIND_PUBLISHED: &str = "api_published";

/// Sends one plain-text email.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct EmailArgs {
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
}

/// Notifies everyone who opted in that an API version went live. Changes is null when
/// the Go side had none (a nil slice), so it stays an Option to store the same JSON.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct PublishedArgs {
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub api_name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub changes: Option<Vec<String>>,
    #[serde(default)]
    pub docs_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[derive(Deserialize)]
    struct Cases {
        args: Vec<ArgsCase>,
    }
    #[derive(Deserialize)]
    struct ArgsCase {
        kind: String,
        args: Value,
    }

    #[test]
    fn kinds_are_the_stored_names() {
        assert_eq!(KIND_EMAIL, "email");
        assert_eq!(KIND_PUBLISHED, "api_published");
    }

    /// The args the Go server marshalled for the fixtures come back out of Rust the same
    /// (jsonb compares by value, so the JSON is compared as values, not bytes).
    #[test]
    fn args_round_trip_as_the_go_server_stores_them() {
        let cases: Cases =
            serde_json::from_str(include_str!("../../fixtures/jobs/cases.json")).unwrap();
        for c in cases.args {
            let back = match c.kind.as_str() {
                KIND_EMAIL => serde_json::to_value(
                    serde_json::from_value::<EmailArgs>(c.args.clone()).unwrap(),
                ),
                KIND_PUBLISHED => serde_json::to_value(
                    serde_json::from_value::<PublishedArgs>(c.args.clone()).unwrap(),
                ),
                other => panic!("unknown kind {other}"),
            }
            .unwrap();
            assert_eq!(back, c.args, "{}", c.kind);
        }
    }
}
