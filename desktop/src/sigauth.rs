//! AWS Signature Version 4 and HTTP Digest, computed the way the server's
//! runner computes them (`signAWS` and `digestAuthorization` in
//! server/api/rust/engine/src/runner/auth.rs), so a request sent from this computer
//! is signed like one the server sends.

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac_sha256(key: &[u8], data: &str) -> Vec<u8> {
    crate::oauth::hmac::<Sha256>(64, key, data.as_bytes())
}

// ----- AWS Signature Version 4 -----

/// RFC 3986 encoding: unreserved characters kept, every other byte as
/// uppercase %XX (a space is %20).
fn aws_escape(s: &[u8]) -> String {
    let mut out = String::new();
    for &b in s {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One name or value of a sent query as a server reads it: %XX is its byte,
/// + is a space, and a % that doesn't start a valid escape is itself.
fn aws_query_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match (
                    (b[i + 1] as char).to_digit(16),
                    (b[i + 2] as char).to_digit(16),
                ) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// The SigV4 canonical query of the query as sent (`awsCanonicalQuery`):
/// split on & only, empty pairs skipped, each name and value read as the
/// server reads it and encoded once, sorted by name and then by value.
pub fn aws_canonical_query(raw: &str) -> String {
    let mut pairs: Vec<(String, String)> = raw
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (
                aws_escape(&aws_query_decode(k)),
                aws_escape(&aws_query_decode(v)),
            )
        })
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// What AWS signs for a request.
pub struct AwsRequest<'a> {
    pub method: &'a str,
    pub url: &'a url::Url,
    /// The headers sent, before signing (only content-type and x-amz-* are signed).
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

pub struct AwsKeys<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub session_token: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// The headers SigV4 adds (X-Amz-Date, X-Amz-Content-Sha256, the session
/// token when there is one, and Authorization). `amz_date` is
/// `YYYYMMDDTHHMMSSZ` in UTC.
pub fn aws_sign(req: &AwsRequest, keys: &AwsKeys, amz_date: &str) -> Vec<(String, String)> {
    let day = &amz_date[..8];
    let payload_hash = sha256_hex(req.body);
    let mut added = vec![
        ("X-Amz-Date".to_string(), amz_date.to_string()),
        ("X-Amz-Content-Sha256".to_string(), payload_hash.clone()),
    ];
    if !keys.session_token.is_empty() {
        added.push((
            "X-Amz-Security-Token".to_string(),
            keys.session_token.to_string(),
        ));
    }
    let mut host = req.url.host_str().unwrap_or("").to_string();
    if let Some(port) = req.url.port() {
        host = format!("{host}:{port}");
    }
    // Canonical headers: host plus every x-amz-* and content-type header,
    // the values of a repeated one joined with commas.
    let mut values: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    values.insert("host".into(), vec![host]);
    for (k, v) in req.headers.iter().filter(|(k, _)| {
        let lk = k.to_ascii_lowercase();
        // The signature's own headers replace any typed ones.
        !added.iter().any(|(a, _)| a.eq_ignore_ascii_case(k))
            && (lk.starts_with("x-amz-") || lk == "content-type")
    }) {
        values
            .entry(k.to_ascii_lowercase())
            .or_default()
            .push(v.clone());
    }
    for (k, v) in &added {
        values
            .entry(k.to_ascii_lowercase())
            .or_default()
            .push(v.clone());
    }
    let canon_headers: String = values
        .iter()
        .map(|(n, v)| format!("{n}:{}\n", v.join(",").trim()))
        .collect();
    let signed = values.keys().cloned().collect::<Vec<_>>().join(";");
    let path = if req.url.path().is_empty() {
        "/"
    } else {
        req.url.path()
    };
    let canonical = [
        req.method,
        path,
        &aws_canonical_query(req.url.query().unwrap_or("")),
        &canon_headers,
        &signed,
        &payload_hash,
    ]
    .join("\n");
    let scope = format!("{day}/{}/{}/aws4_request", keys.region, keys.service);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical.as_bytes())
    );
    let key = hmac_sha256(
        &hmac_sha256(
            &hmac_sha256(
                &hmac_sha256(format!("AWS4{}", keys.secret_key).as_bytes(), day),
                keys.region,
            ),
            keys.service,
        ),
        "aws4_request",
    );
    let sig = hex(&hmac_sha256(&key, &to_sign));
    added.push((
        "Authorization".to_string(),
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}",
            keys.access_key
        ),
    ));
    added
}

/// Now as an AWS date (`YYYYMMDDTHHMMSSZ`, UTC).
pub fn amz_now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string()
}

// ----- HTTP Digest -----

/// Splits `a=b, c="d, e"` on commas outside quotes.
fn split_params(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ',' if !quoted => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// The Authorization header that answers a `WWW-Authenticate: Digest`
/// challenge (RFC 7616, MD5 and SHA-256, qop=auth). `uri` is the path and
/// query sent; `cnonce` the client nonce.
pub fn digest_authorization(
    challenge: &str,
    method: &str,
    uri: &str,
    username: &str,
    password: &str,
    cnonce: &str,
) -> Result<String> {
    let Some(rest) = challenge.trim().strip_prefix("Digest ") else {
        bail!("the server didn't offer Digest authentication");
    };
    let mut params = std::collections::HashMap::new();
    for part in split_params(rest) {
        let (k, v) = part.split_once('=').unwrap_or((&part, ""));
        params.insert(
            k.trim().to_ascii_lowercase(),
            v.trim().trim_matches('"').to_string(),
        );
    }
    let get = |k: &str| params.get(k).map_or("", |v| v.as_str());
    let sum: fn(&str) -> String = match get("algorithm").to_ascii_uppercase().as_str() {
        "" | "MD5" => |s| hex(&md5::Md5::digest(s.as_bytes())),
        "SHA-256" => |s| sha256_hex(s.as_bytes()),
        _ => bail!("Digest algorithm {} isn't supported", get("algorithm")),
    };
    let ha1 = sum(&format!("{username}:{}:{password}", get("realm")));
    let ha2 = sum(&format!("{method}:{uri}"));
    let nc = "00000001";
    let qop = get("qop").contains("auth");
    let response = if qop {
        sum(&format!("{ha1}:{}:{nc}:{cnonce}:auth:{ha2}", get("nonce")))
    } else {
        sum(&format!("{ha1}:{}:{ha2}", get("nonce")))
    };
    let mut out = format!(
        r#"Digest username="{username}", realm="{}", nonce="{}", uri="{uri}", response="{response}""#,
        get("realm"),
        get("nonce")
    );
    if !get("algorithm").is_empty() {
        out += &format!(", algorithm={}", get("algorithm"));
    }
    if !get("opaque").is_empty() {
        out += &format!(r#", opaque="{}""#, get("opaque"));
    }
    if qop {
        out += &format!(r#", qop=auth, nc={nc}, cnonce="{cnonce}""#);
    }
    Ok(out)
}

/// A random client nonce (16 hex digits, as the server makes one).
pub fn cnonce() -> String {
    hex(&rand::random::<[u8; 8]>())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";

    fn keys() -> AwsKeys<'static> {
        AwsKeys {
            access_key: "AKIDEXAMPLE",
            secret_key: SECRET,
            session_token: "",
            region: "us-east-1",
            service: "service",
        }
    }

    /// The cases of TestAWSCanonicalQueryCoversEverySentPair in
    /// server/api/rust/engine/src/runner/auth_tests.rs.
    #[test]
    fn the_canonical_query_matches_the_server() {
        for (sent, want) in [
            ("a=%zz&b=1", "a=%25zz&b=1"),
            ("a=50%&b=%4", "a=50%25&b=%254"),
            ("a=1;c=2&b=1", "a=1%3Bc%3D2&b=1"),
            ("a;b=1", "a%3Bb=1"),
            ("b=2&a=1&b=1&a=%20x&b=10", "a=%20x&a=1&b=1&b=10&b=2"),
            ("flag&a=1", "a=1&flag="),
            ("a=&b", "a=&b="),
            ("q=a%20b&e=%2f&u=%C3%A9", "e=%2F&q=a%20b&u=%C3%A9"),
            ("q=a+b&p=1%2B1", "p=1%2B1&q=a%20b"),
            (
                "k=A-z_0.9~&r=/x:y*,!(')@$",
                "k=A-z_0.9~&r=%2Fx%3Ay%2A%2C%21%28%27%29%40%24",
            ),
            ("a=b=c", "a=b%3Dc"),
            ("a=1&&b=2&", "a=1&b=2"),
            ("a-b=1&a=2", "a=2&a-b=1"),
            ("b=1&B=2&%7A=3&a%20=4", "B=2&a%20=4&b=1&z=3"),
            ("", ""),
        ] {
            assert_eq!(aws_canonical_query(sent), want, "{sent}");
        }
    }

    /// The signatures botocore (AWS's Python SDK) gives, as checked in
    /// TestAWSSigV4SignsTheSentQuery on the server.
    #[test]
    fn signatures_match_botocore() {
        for (query, want) in [
            (
                "a=%zz&b=1",
                "d931acfc54b981ef92ead7b33abcfbab4f364178dd66adcaf56ce7a3e1977de6",
            ),
            (
                "a=1;c=2&b=1",
                "f25dc83ff013251490276ed426ec01268e72cf64431988f8f383cada787911bc",
            ),
            (
                "b=2&a=1&b=1&a=%20x",
                "c4b23b2cad8a7f8f8c6f933fe49c19b329e407ce6923315e87ab4b837f9d49cc",
            ),
            (
                "flag&a=1",
                "b4f31939191cf901245b0bd395ec8cf0b8e195854d245e8950d744a88b5e1000",
            ),
            (
                "Action=ListUsers&Version=2010-05-08",
                "acdc3951e016a00f8339576de38186a503d030905fc8fc51393f4abc08932b09",
            ),
        ] {
            let mut url = url::Url::parse("https://example.amazonaws.com/").unwrap();
            url.set_query(Some(query));
            assert_eq!(url.query(), Some(query));
            let added = aws_sign(
                &AwsRequest {
                    method: "GET",
                    url: &url,
                    headers: &[],
                    body: b"",
                },
                &keys(),
                "20150830T123600Z",
            );
            let authz = &added.iter().find(|(k, _)| k == "Authorization").unwrap().1;
            assert_eq!(
                authz,
                &format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
                     SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={want}"
                ),
                "{query}"
            );
        }
    }

    #[test]
    fn content_type_and_the_session_token_are_signed() {
        let url = url::Url::parse("https://iam.amazonaws.com/?Action=ListUsers").unwrap();
        let added = aws_sign(
            &AwsRequest {
                method: "POST",
                url: &url,
                headers: &[
                    ("Content-Type".into(), "application/json".into()),
                    ("X-Other".into(), "1".into()),
                ],
                body: b"{}",
            },
            &AwsKeys {
                session_token: "tok",
                ..keys()
            },
            "20150830T123600Z",
        );
        let get = |n: &str| added.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(get("X-Amz-Security-Token"), Some("tok"));
        assert_eq!(
            get("X-Amz-Content-Sha256"),
            Some(sha256_hex(b"{}").as_str())
        );
        assert!(get("Authorization").unwrap().contains(
            "SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token,"
        ));
    }

    /// RFC 2617's worked example (MD5, qop=auth).
    #[test]
    fn digest_answers_the_rfc_example() {
        let a = digest_authorization(
            r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
            "GET",
            "/dir/index.html",
            "Mufasa",
            "Circle Of Life",
            "0a4f113b",
        )
        .unwrap();
        assert_eq!(
            a,
            r#"Digest username="Mufasa", realm="testrealm@host.com", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", uri="/dir/index.html", response="6629fae49393a05397450978507c4ef1", opaque="5ccc069c403ebaf9f0171e9517f40e41", qop=auth, nc=00000001, cnonce="0a4f113b""#
        );
    }

    #[test]
    fn digest_without_qop_sha256_and_refusals() {
        let a = digest_authorization(r#"Digest realm="r", nonce="n""#, "GET", "/", "u", "p", "c")
            .unwrap();
        let ha1 = hex(&md5::Md5::digest(b"u:r:p"));
        let ha2 = hex(&md5::Md5::digest(b"GET:/"));
        let want = hex(&md5::Md5::digest(format!("{ha1}:n:{ha2}").as_bytes()));
        assert!(a.ends_with(&format!(r#"response="{want}""#)), "{a}");
        let a = digest_authorization(
            r#"Digest realm="r", nonce="n", algorithm=SHA-256, qop="auth""#,
            "GET",
            "/",
            "u",
            "p",
            "c",
        )
        .unwrap();
        assert!(a.contains(", algorithm=SHA-256"), "{a}");
        assert!(digest_authorization("Basic realm=\"r\"", "GET", "/", "u", "p", "c").is_err());
        assert!(
            digest_authorization(
                "Digest nonce=\"n\", algorithm=MD5-sess",
                "GET",
                "/",
                "u",
                "p",
                "c"
            )
            .is_err()
        );
    }
}
