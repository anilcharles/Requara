//! Azure Blob storage against a real service or the Azurite emulator. Runs only when
//! REQUARA_TEST_AZURE_BLOB_URL is set; see CONTRIBUTING.md. With REQUARA_TEST_AZURE_BLOB_KEY it
//! signs with the account key; without it, as the server's Azure identity (IDENTITY_ENDPOINT,
//! AZURE_* as at run time).

use requara_server::azure_blob::AzureBlob;

#[tokio::test]
async fn blobs_against_a_real_account() {
    let Ok(url) = std::env::var("REQUARA_TEST_AZURE_BLOB_URL") else {
        eprintln!("skipped: REQUARA_TEST_AZURE_BLOB_URL is not set");
        return;
    };
    let key = std::env::var("REQUARA_TEST_AZURE_BLOB_KEY").unwrap_or_default();
    let env = |k: &str| std::env::var(k).ok();
    let container = format!("requara-test-{}", std::process::id());
    // The first connect makes the container, the second finds it.
    AzureBlob::new(&url, &container, &key, &env).await.unwrap();
    let store = AzureBlob::new(&url, &container, &key, &env).await.unwrap();

    let big = "0123456789abcdef".repeat(400_000).into_bytes(); // 6.4 MB
    let bodies: [(&str, &[u8]); 4] = [
        ("history/large one", &big),
        ("history/empty", b""),
        ("history/binary", &[0, 1, 2, 255, 254, b'\r', b'\n', 0]),
        ("history/Zoë ✓", "Zoë ✓".as_bytes()),
    ];
    for (name, body) in bodies {
        store.put(name, body, "").await.unwrap();
        assert_eq!(store.get(name).await.unwrap(), body, "{name}");
    }
    store
        .put("history/empty", b"now not", "text/plain")
        .await
        .unwrap();
    assert_eq!(store.get("history/empty").await.unwrap(), b"now not");
    for (name, _) in bodies {
        store.delete(name).await.unwrap();
    }
    let gone = store.get("history/binary").await.unwrap_err();
    assert!(format!("{gone:#}").contains("BlobNotFound"), "{gone:#}");
    store.delete("history/binary").await.unwrap();
}
