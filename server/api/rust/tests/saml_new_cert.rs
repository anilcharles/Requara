//! A SAML identity provider that changes its certificate while the server runs. The sidecar is a
//! script that trusts the certificate the metadata names, so this needs no Go and no database.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

use requara_server::{auth::saml::SamlProvider, config_providers::AuthProvider};

/// Counts its metadata reads in "reads" beside it. saml-finish takes a response signed with the
/// certificate that is in the metadata it is given.
const SIDECAR: &str = r#"#!/bin/sh
dir=$(dirname "$0")
in=$(cat)
case "$1" in
  saml-idp-metadata) echo x >> "$dir/reads"; cat "$dir/metadata" ;;
  saml-finish)
    signed=${in#*signed-by-}; signed=${signed%%\"*}
    case "$in" in
      *"has-$signed"*) echo '{"subject":"ada","email":"ada@example.test"}' ;;
      *) echo '{"code":"untrusted_cert","error":"rejected"}' >&2; exit 1 ;;
    esac ;;
esac
"#;

#[tokio::test]
async fn a_new_certificate_is_read_from_the_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("spec-tools"), SIDECAR).unwrap();
    std::fs::set_permissions(at("spec-tools"), PermissionsExt::from_mode(0o755)).unwrap();
    // The only test of this file, so nothing else reads the environment.
    unsafe { std::env::set_var("REQUARA_SPEC_TOOLS", at("spec-tools")) };
    let metadata = |s: &str| std::fs::write(at("metadata"), s).unwrap();
    let reads = || {
        std::fs::read_to_string(at("reads"))
            .unwrap()
            .lines()
            .count()
    };

    metadata("has-one");
    let sp = SamlProvider::new(
        AuthProvider {
            id: "corp".into(),
            saml_metadata_file: "the script knows".into(),
            ..Default::default()
        },
        "https://requara.test",
    );
    assert_eq!(
        sp.finish("id-1", "signed-by-one").await.unwrap().subject,
        "ada"
    );
    assert_eq!(reads(), 1);

    metadata("has-two");
    let who = sp.finish("id-2", "signed-by-two").await.unwrap();
    assert_eq!(who.email, "ada@example.test");
    assert_eq!(reads(), 2);
    sp.finish("id-3", "signed-by-two").await.unwrap();

    // Responses nobody signed don't make the server read it over and over.
    for _ in 0..3 {
        let e = sp.finish("id-4", "signed-by-nobody").await.unwrap_err();
        assert_eq!(e, "rejected");
    }
    assert_eq!(reads(), 2);
}
