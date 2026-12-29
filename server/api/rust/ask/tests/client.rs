//! A provider's client that can't be made. Alone in its file: the TLS provider is the whole
//! process's, and the other tests set it.

use requara_ask::provider::{Kind, Provider, Session};

#[tokio::test]
async fn a_client_that_cant_be_made_is_not_a_refused_key() {
    let with = |key: &str| Provider {
        kind: Kind::Anthropic,
        // Nothing listens there, and nothing here gets as far as asking.
        address: "http://127.0.0.1:1".into(),
        key: key.into(),
    };
    let p = with("sk-ant-not-a-key");
    let session = Session::new(&p, "m", None, "", &[], &[("user".into(), "Hi".into())]);
    for fail in [p.models().await.unwrap_err(), session.err().unwrap()] {
        assert_eq!(fail.code, "setup_failed");
        assert_eq!(
            fail.message,
            "The connection to Anthropic couldn't be set up"
        );
    }

    // Making a configuration sets the process's TLS provider.
    let _ = rustls::ClientConfig::builder();
    let fail = with("sk-ant\nnot-a-key").models().await.unwrap_err();
    assert_eq!(fail.code, "key_refused");
    assert_eq!(
        fail.message,
        "The key has characters that a key can't have. Enter it again"
    );
}
