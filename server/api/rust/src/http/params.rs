//! Go's urlParam and notFound: path parameters are unescaped, and "no row" is
//! told apart from other database errors.

/// A path parameter, unescaped: user ids such as "company:1234" arrive as
/// "company%3A1234". Falls back to the raw value when it does not decode.
pub fn url_param(raw: &str) -> String {
    // Go's url.PathUnescape fails the whole value on any bad escape and keeps it raw.
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let ok =
                i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit();
            if !ok {
                return raw.to_string();
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

/// Go's notFound: true when the query found no row.
pub fn not_found(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::RowNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_escape_keeps_the_whole_value_raw_as_go_does() {
        assert_eq!(url_param("a%41%zz"), "a%41%zz");
        assert_eq!(url_param("a%4"), "a%4");
    }

    #[test]
    fn escaped_ids_are_unescaped() {
        assert_eq!(url_param("company%3A1234"), "company:1234");
        assert_eq!(url_param("plain"), "plain");
    }

    #[test]
    fn only_a_missing_row_is_not_found() {
        assert!(not_found(&sqlx::Error::RowNotFound));
        assert!(!not_found(&sqlx::Error::PoolTimedOut));
    }
}
