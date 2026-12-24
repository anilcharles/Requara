//! The name of a mock server, an API or a workspace as it stands in an address.

/// How often a create picks another slug because someone else just took the one it picked.
/// Each time, one of the others got through.
pub const TRIES: usize = 100;

/// Go's slugify: lower case, every run of other characters a "-".
pub fn slugify(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// The slug of a name, or the fallback for a name without Latin letters or digits.
pub fn slug_or(name: &str, fallback: &str) -> String {
    let slug = slugify(name);
    if slug.is_empty() {
        fallback.into()
    } else {
        slug
    }
}

/// The base itself, or with the first number from 2 that is not taken.
pub fn free(base: &str, taken: &[String]) -> String {
    let is_free = |s: &String| !taken.contains(s);
    std::iter::once(base.to_string())
        .chain((2..).map(|n: u64| format!("{base}-{n}")))
        .find(is_free)
        .expect("the numbers don't run out")
}

/// What a create answers when every try lost.
pub fn none_free(base: &str) -> sqlx::Error {
    sqlx::Error::Protocol(format!("no free slug for {base} after {TRIES} tries"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_gos() {
        assert_eq!(slugify("  Payments API (v2) "), "payments-api-v2");
        assert_eq!(slugify("Caf\u{e9} 24/7"), "caf-24-7");
        assert_eq!(slugify("  --A__b!! "), "a-b");
        assert_eq!(slugify("Ünï 1"), "n-1");
        assert_eq!(slugify("!!"), "");
    }

    #[test]
    fn a_name_without_latin_letters_gets_the_fallback() {
        assert_eq!(slug_or("支付接口", "mock"), "mock");
        assert_eq!(slug_or("Pets", "mock"), "pets");
    }

    #[test]
    fn the_first_free_number_is_taken() {
        let taken = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(free("a", &[]), "a");
        assert_eq!(free("a", &taken(&["a-b", "a-2"])), "a");
        assert_eq!(free("a", &taken(&["a", "a-b"])), "a-2");
        assert_eq!(free("a", &taken(&["a", "a-3"])), "a-2");
        assert_eq!(free("a", &taken(&["a", "a-2", "a-3"])), "a-4");
    }
}
