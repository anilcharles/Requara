//! The secrets the server reads from OpenBao at start (internal/config/load_test.go). A read that
//! fails stops the start: an unread admin list would take everyone's admin rights away, and an
//! unread client secret would break sign-in (issue #971).

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use requara_server::{
    bao::Client,
    config::Storage,
    config::{Secret, Secrets},
    routes::parse_admins,
};
use serde_json::{Value, json};

/// How the stand-in OpenBao answers the read of a secret.
#[derive(Clone)]
enum Answer {
    Is(StatusCode, Value),
    /// Not JSON, as from a proxy in between.
    Says(StatusCode, &'static str),
    /// It takes the connection and never answers.
    Stalls,
}
use Answer::{Is, Says, Stalls};

fn secret(key: &str, value: &str) -> Answer {
    Is(
        StatusCode::OK,
        json!({ "data": { "data": { key: value }, "metadata": { "version": 1 } } }),
    )
}

/// Secrets::read against a stand-in OpenBao that has the required secrets, changed by `answers`.
async fn read(providers: &str, answers: &[(&'static str, Answer)]) -> anyhow::Result<Secrets> {
    read_with(Storage::S3, providers, answers).await
}

async fn read_with(
    storage: Storage,
    providers: &str,
    answers: &[(&'static str, Answer)],
) -> anyhow::Result<Secrets> {
    let mut all: HashMap<&str, Answer> = ["postgres", "s3", "smtp", "session"]
        .map(|n| (n, secret("k", n)))
        .into();
    all.extend(answers.iter().cloned());
    let app = Router::new()
        .route(
            "/v1/auth/approle/login",
            post(|| async { Json(json!({ "auth": { "client_token": "t" } })) }),
        )
        .route(
            "/v1/secret/data/requara/prod/{name}",
            get(move |Path(name): Path<String>| async move {
                match all.get(name.as_str()) {
                    Some(Is(status, body)) => (*status, Json(body.clone())).into_response(),
                    Some(Says(status, text)) => (*status, *text).into_response(),
                    Some(Stalls) => std::future::pending::<Response>().await,
                    None => (StatusCode::NOT_FOUND, Json(json!({ "errors": [] }))).into_response(),
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Client::login(&format!("http://{addr}"), "role", "secret").await?;
    Secrets::read(&client, "prod", providers, storage).await
}

async fn refused(providers: &str, name: &'static str, answer: Answer) -> String {
    format!(
        "{:#}",
        read(providers, &[(name, answer)]).await.unwrap_err()
    )
}

fn failures() -> Vec<Answer> {
    let mut out: Vec<Answer> = [403, 500, 503]
        .map(|s| {
            Is(
                StatusCode::from_u16(s).unwrap(),
                json!({ "errors": ["no"] }),
            )
        })
        .into();
    // An answer that is not a secret says nothing about what is in it either.
    out.push(Is(StatusCode::OK, json!({})));
    out.push(Is(
        StatusCode::NOT_FOUND,
        json!({ "data": { "metadata": {} } }),
    ));
    out.push(Says(StatusCode::OK, "<html>"));
    out.push(Says(StatusCode::NOT_FOUND, "<html>Not Found</html>"));
    out
}

#[tokio::test]
async fn an_optional_secret_that_cannot_be_read_stops_the_start() {
    for (providers, name) in [("okta", "admins"), ("okta", "auth"), ("", "oidc")] {
        for answer in failures() {
            let err = refused(providers, name, answer).await;
            assert!(
                err.contains(&format!("read on secret/data/requara/prod/{name}")),
                "{err}"
            );
        }
    }
}

#[tokio::test]
async fn a_read_that_times_out_stops_the_start() {
    // Read once, when the client is made. No other test in this file needs a longer timeout.
    // SAFETY: only this process's OpenBao clients read it.
    unsafe { std::env::set_var("BAO_CLIENT_TIMEOUT", "5s") };
    let err = refused("okta", "admins", Stalls).await;
    assert!(
        err.contains("read on secret/data/requara/prod/admins"),
        "{err}"
    );
}

#[tokio::test]
async fn a_required_secret_must_be_there() {
    for name in ["postgres", "s3", "smtp", "session"] {
        let mut answers = failures();
        answers.push(Is(StatusCode::NOT_FOUND, json!({ "errors": [] })));
        for answer in answers {
            let err = refused("okta", name, answer).await;
            assert!(
                err.contains(&format!("read secret/requara/prod/{name}")),
                "{err}"
            );
        }
    }
}

#[tokio::test]
async fn azure_storage_reads_the_blob_secret_instead_of_s3() {
    let no = || Is(StatusCode::FORBIDDEN, json!({ "errors": ["no"] }));
    let s = read_with(
        Storage::Azure,
        "okta",
        &[("blob", secret("url", "u")), ("s3", no())],
    )
    .await
    .unwrap();
    assert_eq!(s.blob.get("url").map(String::as_str), Some("u"));
    assert!(s.s3.is_empty());
    let err = read_with(Storage::Azure, "okta", &[]).await.unwrap_err();
    assert!(format!("{err:#}").contains("requara/prod/blob"), "{err:#}");
}

#[tokio::test]
async fn only_the_provider_secret_in_use_is_read() {
    let no = || Is(StatusCode::FORBIDDEN, json!({ "errors": ["no"] }));
    let s = read(
        "okta",
        &[("auth", secret("okta_client_secret", "x")), ("oidc", no())],
    )
    .await
    .unwrap();
    assert_eq!(s.auth["okta_client_secret"], "x");
    let s = read("", &[("oidc", secret("issuer", "x")), ("auth", no())])
        .await
        .unwrap();
    assert_eq!(s.oidc["issuer"], "x");
}

#[tokio::test]
async fn a_missing_secret_and_an_empty_list_are_no_admins() {
    let s = read("okta", &[]).await.unwrap();
    assert!(s.admins.is_empty(), "never written");
    assert_eq!(s.auth, Secret::new(), "a public client has no secret");
    let s = read("okta", &[("admins", Says(StatusCode::NOT_FOUND, ""))])
        .await
        .unwrap();
    assert!(s.admins.is_empty(), "a 404 without a body");
    // What OpenBao 2.4 answers for a secret whose last version was deleted.
    let deleted = json!({ "data": { "data": null, "metadata": { "deletion_time": "2026-12-17T00:00:00Z" } } });
    let s = read(
        "okta",
        &[("admins", Is(StatusCode::NOT_FOUND, deleted.clone()))],
    )
    .await
    .unwrap();
    assert!(s.admins.is_empty(), "deleted");
    // A deleted smtp secret turns mail off, as in Go; only a missing one stops the start.
    let s = read("okta", &[("smtp", Is(StatusCode::NOT_FOUND, deleted))])
        .await
        .unwrap();
    assert!(s.smtp.is_empty());
    for (emails, want) in [("", vec![]), ("ops@acme.com", vec!["ops@acme.com"])] {
        let s = read("okta", &[("admins", secret("emails", emails))])
            .await
            .unwrap();
        let got = parse_admins(&[("openbao", &s.admins["emails"])]).unwrap();
        assert_eq!(got, want);
    }
}

#[test]
fn secrets_are_not_printed() {
    let s = Secrets {
        session: HashMap::from([("hash_key".into(), "top-secret".into())]),
        ..Default::default()
    };
    assert_eq!(format!("{s:?}"), "Secrets(..)");
}
