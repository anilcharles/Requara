//! GET and HEAD /api/downloads/{file} (internal/api/downloads.go): a redirect to a requara-cli
//! file on the GitHub release of this server's own version. No sign-in.

use std::sync::{Arc, LazyLock};

use axum::{
    Router,
    extract::RawPathParams,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use regex::Regex;

use super::{AppState, login::redirect, version::VERSION};

/// Where the server and requara-cli releases are published.
const RELEASES_URL: &str = "https://github.com/anilcharles/Requara/releases";

/// The requara-cli files the release workflow attaches to each server-vX.Y.Z release.
const CLI_FILES: [&str; 6] = [
    "requara-cli-darwin-arm64.tar.gz",
    "requara-cli-darwin-amd64.tar.gz",
    "requara-cli-linux-amd64.tar.gz",
    "requara-cli-linux-arm64.tar.gz",
    "requara-cli-windows-amd64.zip",
    "requara-cli-checksums.txt",
];

static RELEASE_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$").expect("a valid pattern")
});

pub fn routes() -> Router<Arc<AppState>> {
    // HEAD too, for curl -I.
    Router::new().route(
        "/api/downloads/{file}",
        on(MethodFilter::GET.or(MethodFilter::HEAD), cli_download),
    )
}

async fn cli_download(params: RawPathParams) -> Response {
    let file = params.iter().next().map_or("", |(_, v)| v);
    answer(file, VERSION)
}

/// A dev build has no release: 404 with a text pointer, never a redirect to a page that
/// curl -fLO would save as the archive.
fn answer(file: &str, version: &str) -> Response {
    if !CLI_FILES.contains(&file) {
        return not_found("404 page not found".into());
    }
    if !RELEASE_VERSION.is_match(version) {
        return not_found(format!(
            "dev build: download requara-cli from {RELEASES_URL}?q=server-v&expanded=true"
        ));
    }
    redirect(
        &format!("{RELEASES_URL}/download/server-v{version}/{file}"),
        &[],
    )
}

/// Go's http.Error with a 404.
fn not_found(text: String) -> Response {
    (
        StatusCode::NOT_FOUND,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        text + "\n",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go's TestCLIDownload.
    #[tokio::test]
    async fn the_release_of_this_version_is_where_the_files_are() {
        for version in ["0.1.6", "0.2.0-beta.1"] {
            for file in CLI_FILES {
                let res = answer(file, version);
                assert_eq!(res.status(), StatusCode::FOUND);
                assert_eq!(
                    res.headers()[header::LOCATION],
                    format!("{RELEASES_URL}/download/server-v{version}/{file}").as_str()
                );
            }
        }
        for (file, version) in [
            ("requara-cli-linux-amd64.tar.gz", "dev"),
            ("requara-selfhost-0.1.6.tar.gz", "0.1.6"),
            ("../../evil", "0.1.6"),
        ] {
            let res = answer(file, version);
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{file} {version}");
            assert!(res.headers().get(header::LOCATION).is_none());
        }
        let res = answer("requara-cli-linux-amd64.tar.gz", "dev");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(
            body,
            "dev build: download requara-cli from https://github.com/anilcharles/Requara/releases?q=server-v&expanded=true\n"
        );
    }
}
