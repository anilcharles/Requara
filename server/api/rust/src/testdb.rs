//! Where the database tests find their Postgres (Go's internal/testdb).
//!
//! Tests read the server to use from REQUARA_TEST_DATABASE_URL. Without it they are skipped;
//! with REQUARA_TEST_DATABASE_REQUIRED=1 (or true) they fail instead, so a missing database
//! can't pass unnoticed.

/// Names the Postgres server tests may create databases on.
pub const URL_VAR: &str = "REQUARA_TEST_DATABASE_URL";
/// Turns the skip into a failure when set to 1 or true.
pub const REQUIRED_VAR: &str = "REQUARA_TEST_DATABASE_REQUIRED";

const HOW_TO: &str = "REQUARA_TEST_DATABASE_URL is not set, so tests that need Postgres don't run. \
Start one with ./dev/scripts/dev-up.sh and set \
REQUARA_TEST_DATABASE_URL=postgres://requara:requara@localhost:5433/requara \
(each test creates its own database there and drops it afterwards).";

/// The test Postgres, or None (with a note) when none is configured. Panics, failing the test,
/// when none is configured and REQUARA_TEST_DATABASE_REQUIRED is 1 or true.
pub fn url() -> Option<String> {
    pick(
        std::env::var(URL_VAR).ok(),
        std::env::var(REQUIRED_VAR).ok(),
    )
}

fn pick(url: Option<String>, required: Option<String>) -> Option<String> {
    if let Some(u) = url.filter(|u| !u.is_empty()) {
        return Some(u);
    }
    if matches!(required.as_deref(), Some("1" | "true")) {
        panic!("{HOW_TO} {REQUIRED_VAR} is set, so this is a failure, not a skip.");
    }
    eprintln!("skipped: {HOW_TO}");
    None
}

#[cfg(test)]
mod tests {
    use super::pick;

    #[test]
    fn a_configured_database_is_used() {
        assert_eq!(pick(Some("pg".into()), Some("1".into())), Some("pg".into()));
    }

    #[test]
    fn without_one_the_test_is_skipped() {
        assert_eq!(pick(None, None), None);
        assert_eq!(pick(Some(String::new()), Some("0".into())), None);
    }

    #[test]
    #[should_panic(expected = "is a failure, not a skip")]
    fn without_one_a_required_database_fails() {
        pick(None, Some("1".into()));
    }

    #[test]
    #[should_panic(expected = "is a failure, not a skip")]
    fn true_is_required_too() {
        pick(Some(String::new()), Some("true".into()));
    }
}
