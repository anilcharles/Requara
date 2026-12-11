//! Sign-in to an organization: the server a link names, the rule for switching
//! servers, and how each sign-in option looks (#539). Pure functions, so the
//! rules are tested without a window. The panel is in `app/sign_in.rs`.

use crate::api::Provider;
use crate::settings::normalize_server_url;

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

/// How a sign-in button's mark is drawn, as the web's `ProviderMark` in
/// `SignInOptions.tsx`: the provider's real logo, or a letter square for a
/// provider with no logo in `branding/provider-logos`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// The logo at this asset path, 18 px in the 22 px slot with nothing
    /// behind it. A `mono` logo (`fill="currentColor"`) is drawn in the
    /// theme's text colour; the others keep their own colours.
    Logo { path: &'static str, mono: bool },
    /// A square in the provider's colour (`0xRRGGBB`) with white initials.
    Letters { fill: u32, text: String },
}

/// The providers with a logo: product, asset path, and whether it is drawn
/// in the text colour. ADFS takes Microsoft's logo, as on the web.
const LOGOS: [(&str, &str, bool); 10] = [
    ("google", "provider-logos/google.svg", false),
    ("microsoft", "provider-logos/microsoft.svg", false),
    ("adfs", "provider-logos/microsoft.svg", false),
    ("github", "provider-logos/github.svg", true),
    ("gitlab", "provider-logos/gitlab.svg", false),
    ("okta", "provider-logos/okta.svg", false),
    ("auth0", "provider-logos/auth0.svg", false),
    ("keycloak", "provider-logos/keycloak.svg", true),
    ("authentik", "provider-logos/authentik.svg", false),
    ("fusionauth", "provider-logos/fusionauth.svg", false),
];

/// The letter squares of the providers with no logo, as the web has them.
const LETTERS: [(&str, u32, &str); 8] = [
    ("zitadel", 0x5469D4, "Z"),
    ("onelogin", 0x1C1F2A, "1"),
    ("jumpcloud", 0x13A8A8, "JC"),
    ("ping", 0xB3282D, "P"),
    ("cognito", 0xDD344C, "AWS"),
    ("dex", 0x3F5AA8, "dex"),
    ("casdoor", 0x443D80, "C"),
    ("email", 0x595959, "@"),
];

/// The mark on a sign-in button. An unknown provider gets an accent square
/// with the first letter of its name.
pub fn mark(product: &str, name: &str) -> Mark {
    if let Some((_, path, mono)) = LOGOS.iter().find(|(id, _, _)| *id == product) {
        return Mark::Logo { path, mono: *mono };
    }
    match LETTERS.iter().find(|(id, _, _)| *id == product) {
        Some((_, fill, text)) => Mark::Letters {
            fill: *fill,
            text: (*text).to_string(),
        },
        None => {
            let initial = name
                .trim()
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "?".into());
            Mark::Letters {
                fill: 0x3D8BFF,
                text: initial,
            }
        }
    }
}

/// The logo files, bundled at build time from `branding/provider-logos`,
/// the one copy the web uses too. `None` for any other asset path.
pub fn logo_asset(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "provider-logos/google.svg" => include_bytes!("../../branding/provider-logos/google.svg"),
        "provider-logos/microsoft.svg" => {
            include_bytes!("../../branding/provider-logos/microsoft.svg")
        }
        "provider-logos/github.svg" => include_bytes!("../../branding/provider-logos/github.svg"),
        "provider-logos/gitlab.svg" => include_bytes!("../../branding/provider-logos/gitlab.svg"),
        "provider-logos/okta.svg" => include_bytes!("../../branding/provider-logos/okta.svg"),
        "provider-logos/auth0.svg" => include_bytes!("../../branding/provider-logos/auth0.svg"),
        "provider-logos/keycloak.svg" => {
            include_bytes!("../../branding/provider-logos/keycloak.svg")
        }
        "provider-logos/authentik.svg" => {
            include_bytes!("../../branding/provider-logos/authentik.svg")
        }
        "provider-logos/fusionauth.svg" => {
            include_bytes!("../../branding/provider-logos/fusionauth.svg")
        }
        _ => return None,
    })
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
        assert_eq!(
            mark("google", "Google"),
            Mark::Logo {
                path: "provider-logos/google.svg",
                mono: false
            }
        );
        assert_eq!(
            mark("adfs", "ADFS"),
            Mark::Logo {
                path: "provider-logos/microsoft.svg",
                mono: false
            }
        );
        assert_eq!(
            mark("cognito", "AWS"),
            Mark::Letters {
                fill: 0xDD344C,
                text: "AWS".into()
            }
        );
        assert_eq!(
            mark("", "acme sso"),
            Mark::Letters {
                fill: 0x3D8BFF,
                text: "A".into()
            }
        );
        assert_eq!(
            mark("", ""),
            Mark::Letters {
                fill: 0x3D8BFF,
                text: "?".into()
            }
        );
    }

    #[test]
    fn github_and_keycloak_take_the_text_colour_and_their_squares_are_gone() {
        for product in ["github", "keycloak"] {
            assert!(
                matches!(mark(product, product), Mark::Logo { mono: true, .. }),
                "{product}"
            );
        }
        for product in [
            "microsoft",
            "gitlab",
            "okta",
            "auth0",
            "authentik",
            "fusionauth",
        ] {
            assert!(
                matches!(mark(product, product), Mark::Logo { mono: false, .. }),
                "{product}"
            );
        }
    }

    #[test]
    fn every_logo_is_bundled_and_is_an_svg() {
        for (product, path, _) in LOGOS {
            let bytes = logo_asset(path).unwrap_or_else(|| panic!("{product}: {path}"));
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        assert_eq!(logo_asset("provider-logos/onelogin.svg"), None);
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
