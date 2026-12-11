//! Sign-in to an organization: the server a link names, the rule for switching
//! servers, and how each sign-in option looks (#539). Pure functions, so the
//! rules are tested without a window. The panel is in `app/sign_in.rs`.

use crate::api::Provider;
use crate::settings::normalize_server_url;

/// The address the sign-in panel's field starts with. It is always empty,
/// even when a server is remembered: the panel never shows a server the
/// person didn't type or pick (#765). The remembered server still reconnects
/// at launch and drives the switch prompt of a link.
pub fn field_start(_remembered: Option<&str>) -> &'static str {
    ""
}

/// The URL scheme the desktop app registers: `requara://signin?server=…`.
pub const SCHEME: &str = "requara";

/// Whether a typed or linked address is `http` or `https` (or has no scheme,
/// which is read as https, or http for a local server). Another scheme is
/// refused.
pub fn scheme_allowed(typed: &str) -> bool {
    match typed.trim().split_once("://") {
        None => true,
        Some((scheme, _)) => {
            scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
        }
    }
}

/// The server a `requara://signin?server=…` link names, normalised. `None`
/// for any other link, for a server that is not http or https, and for a
/// link without a server.
pub fn server_from_link(link: &str) -> Option<String> {
    let url = url::Url::parse(link.trim()).ok()?;
    if url.scheme() != SCHEME || url.host_str() != Some("signin") {
        return None;
    }
    let (_, server) = url.query_pairs().find(|(k, _)| k == "server")?;
    if !scheme_allowed(&server) {
        return None;
    }
    normalize_server_url(&server)
}

/// The origin of a server address (scheme, host and port), to compare two
/// servers. `None` when it doesn't parse.
fn origin(server: &str) -> Option<String> {
    url::Url::parse(server)
        .ok()
        .map(|u| u.origin().ascii_serialization())
}

/// Whether a link's `server` differs from the server this copy remembers, so
/// the person must confirm before the app switches. Nothing is remembered:
/// no confirmation.
pub fn needs_switch(remembered: Option<&str>, server: &str) -> bool {
    match remembered {
        None => false,
        Some(r) => origin(r) != origin(server),
    }
}

/// The host of a server without its scheme, as the panel shows it: the host
/// and the port when there is one (`requara.acme.example`, `localhost:8080`).
pub fn host(server: &str) -> String {
    match url::Url::parse(server) {
        Ok(u) => {
            let host = u.host_str().unwrap_or_default();
            match u.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_string(),
            }
        }
        Err(_) => server.to_string(),
    }
}

/// The mark on a sign-in button: the identity provider's colour (`0xRRGGBB`)
/// and its initials, as the web's `SignInOptions.tsx` has them. An unknown
/// provider gets the accent and its first letter.
pub fn mark(product: &str, name: &str) -> (u32, String) {
    const MARKS: [(&str, u32, &str); 18] = [
        ("keycloak", 0x4D4D4D, "KC"),
        ("okta", 0x007DC1, "O"),
        ("auth0", 0xEB5424, "A0"),
        ("microsoft", 0x00A4EF, "M"),
        ("google", 0x4285F4, "G"),
        ("github", 0x24292F, "GH"),
        ("gitlab", 0xFC6D26, "GL"),
        ("authentik", 0xFD4B2D, "ak"),
        ("zitadel", 0x5469D4, "Z"),
        ("onelogin", 0x1C1F2A, "1"),
        ("jumpcloud", 0x13A8A8, "JC"),
        ("ping", 0xB3282D, "P"),
        ("cognito", 0xDD344C, "AWS"),
        ("adfs", 0x0078D4, "AD"),
        ("dex", 0x3F5AA8, "dex"),
        ("casdoor", 0x443D80, "C"),
        ("fusionauth", 0xF58320, "FA"),
        ("email", 0x595959, "@"),
    ];
    match MARKS.iter().find(|(id, _, _)| *id == product) {
        Some((_, color, text)) => (*color, (*text).to_string()),
        None => {
            let initial = name
                .trim()
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "?".into());
            (0x3D8BFF, initial)
        }
    }
}

/// The mark's fill and initials colours in a theme. Decided by the planner
/// (#539): GitHub's mark is #24292F in light, and in dark it is #F0F6FC with
/// dark initials, because #24292F on the dark row is 1.14:1. Every other
/// mark is the same in both themes, with white initials.
pub fn mark_colors(dark: bool, product: &str, name: &str) -> (u32, u32, String) {
    let (fill, text) = mark(product, name);
    if dark && product == "github" {
        (0xF0F6FC, 0x24292F, text)
    } else {
        (fill, 0xFFFFFF, text)
    }
}

/// The second line under an option's name ("Keycloak · OpenID Connect"), as
/// the web's `via()`. Empty when the name already says which provider it is.
pub fn via(p: &Provider) -> String {
    let first = p
        .product_name
        .to_lowercase()
        .split(' ')
        .next()
        .unwrap_or_default()
        .to_string();
    if p.name.to_lowercase().contains(&first) {
        return String::new();
    }
    let kind = if p.kind == "saml" {
        "SAML"
    } else if p.kind == "oidc" && !["google", "microsoft", "gitlab"].contains(&p.product.as_str()) {
        "OpenID Connect"
    } else {
        ""
    };
    [p.product_name.as_str(), kind]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, name: &str, kind: &str, product: &str, product_name: &str) -> Provider {
        Provider {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            product: product.into(),
            product_name: product_name.into(),
        }
    }

    #[test]
    fn a_link_names_a_normalised_server() {
        assert_eq!(
            server_from_link("requara://signin?server=requara.acme.example").as_deref(),
            Some("https://requara.acme.example")
        );
        assert_eq!(
            server_from_link("requara://signin?server=https%3A%2F%2Frequara.acme.example%2F")
                .as_deref(),
            Some("https://requara.acme.example")
        );
        assert_eq!(
            server_from_link("requara://signin?server=http://localhost:8080").as_deref(),
            Some("http://localhost:8080")
        );
    }

    #[test]
    fn other_links_and_schemes_are_refused() {
        assert_eq!(
            server_from_link("https://example.com/signin?server=a.b"),
            None
        );
        assert_eq!(server_from_link("requara://other?server=a.b"), None);
        assert_eq!(server_from_link("requara://signin"), None, "no server");
        assert_eq!(
            server_from_link("requara://signin?server=ftp%3A%2F%2Fa.b"),
            None,
            "only http and https"
        );
        assert_eq!(
            server_from_link("requara://signin?server=javascript%3Aalert(1)"),
            None
        );
        assert_eq!(server_from_link("not a url"), None);
    }

    #[test]
    fn typed_addresses_are_http_or_https() {
        assert!(scheme_allowed("requara.acme.example"));
        assert!(scheme_allowed("https://requara.acme.example"));
        assert!(scheme_allowed("HTTP://localhost:8080"));
        assert!(!scheme_allowed("ftp://requara.acme.example"));
        assert!(!scheme_allowed("file:///etc/hosts"));
    }

    #[test]
    fn the_address_field_never_starts_on_a_remembered_server() {
        assert_eq!(field_start(None), "");
        assert_eq!(field_start(Some("https://requara.acme.example")), "");
        assert_eq!(field_start(Some("http://localhost:5173")), "");
    }

    #[test]
    fn a_different_remembered_server_needs_a_switch() {
        assert!(!needs_switch(None, "https://a.example"));
        assert!(!needs_switch(
            Some("https://a.example"),
            "https://a.example"
        ));
        assert!(!needs_switch(
            Some("https://a.example/"),
            "https://a.example"
        ));
        assert!(needs_switch(Some("https://a.example"), "https://b.example"));
        assert!(needs_switch(Some("https://a.example"), "http://a.example"));
        assert!(needs_switch(
            Some("https://a.example"),
            "https://a.example:8443"
        ));
    }

    #[test]
    fn the_host_shows_its_port_and_no_scheme() {
        assert_eq!(host("https://requara.acme.example"), "requara.acme.example");
        assert_eq!(host("http://localhost:8080"), "localhost:8080");
    }

    #[test]
    fn marks_are_the_webs_and_unknown_ones_take_the_accent() {
        assert_eq!(mark("google", "Google"), (0x4285F4, "G".into()));
        assert_eq!(mark("cognito", "AWS"), (0xDD344C, "AWS".into()));
        assert_eq!(mark("", "acme sso"), (0x3D8BFF, "A".into()));
        assert_eq!(mark("", ""), (0x3D8BFF, "?".into()));
    }

    #[test]
    fn github_is_light_in_dark_and_the_rest_do_not_change() {
        assert_eq!(
            mark_colors(true, "github", "GitHub"),
            (0xF0F6FC, 0x24292F, "GH".into())
        );
        assert_eq!(
            mark_colors(false, "github", "GitHub"),
            (0x24292F, 0xFFFFFF, "GH".into())
        );
        assert_eq!(
            mark_colors(true, "google", "Google"),
            (0x4285F4, 0xFFFFFF, "G".into())
        );
    }

    #[test]
    fn the_second_line_says_which_provider_it_is() {
        // The name already says it: no second line.
        assert_eq!(
            via(&provider("g", "Google", "oidc", "google", "Google")),
            ""
        );
        // Otherwise the product and the protocol.
        assert_eq!(
            via(&provider(
                "k",
                "Fieldline SSO",
                "oidc",
                "keycloak",
                "Keycloak"
            )),
            "Keycloak · OpenID Connect"
        );
        assert_eq!(
            via(&provider("s", "Acme login", "saml", "okta", "Okta")),
            "Okta · SAML"
        );
        assert_eq!(via(&provider("x", "Plain", "", "", "")), "");
    }
}
