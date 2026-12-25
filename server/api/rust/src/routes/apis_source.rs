//! Updating an API from its OpenAPI file (#1137). "Check" fetches the file from the API's source
//! address and says what an update would do; "apply" does it to the draft. Publishing stays a
//! separate step. The fetch is the one URL import uses, with its network guard and size limit.

use std::sync::Arc;

use axum::{
    Router,
    http::StatusCode,
    response::Response,
    routing::{MethodFilter, on},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    AppState,
    apis::{ApiRow, api_or_404, fetch_spec, from_json, to_json, write_json},
    call::{Call, only},
    sync_requests::{follow_names, sync_requests},
};
use crate::{
    call_handler,
    core::spec_merge::{self, Plan},
    http::errors::{http_error, server_error},
    spec::{self, Spec, marshal, sidecar},
};

pub fn routes() -> Router<Arc<AppState>> {
    let post = |h| only(h, &["POST"]);
    Router::new()
        .route(
            "/api/apis/{id}/source",
            only(on(MethodFilter::PUT, call_handler!(keep)), &["PUT"]),
        )
        .route(
            "/api/apis/{id}/source/check",
            post(on(MethodFilter::POST, call_handler!(check))),
        )
        .route(
            "/api/apis/{id}/source/apply",
            post(on(MethodFilter::POST, call_handler!(apply))),
        )
}

/// An address that is saved and fetched again later: http or https, with no password in it.
pub fn source_url(raw: &str) -> Option<&str> {
    let url = raw.trim();
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    (web && !host.is_empty() && !host.contains('@')).then_some(url)
}

const BAD_URL: &str = "Enter the public http or https address of the file, without a password";

/// The file as it is now, compared with the draft.
struct Update {
    api: ApiRow,
    draft: Value,
    file: Value,
    plan: Plan,
    url: String,
    /// Names what was seen, so that only that is applied.
    token: String,
}

async fn update(c: &Call, url: &str) -> Result<Update, Response> {
    let (api, draft) = api_or_404(c).await?;
    let (saved, base): (String, Option<String>) =
        sqlx::query_as("SELECT source_url, source_spec::text FROM apis WHERE id=$1::uuid")
            .bind(&api.id)
            .fetch_one(&c.s.pool)
            .await
            .map_err(|e| server_error(&e))?;
    let url = if url.trim().is_empty() {
        saved
    } else {
        url.trim().to_string()
    };
    if url.is_empty() {
        return Err(http_error(StatusCode::BAD_REQUEST, BAD_URL));
    }
    let Some(url) = source_url(&url).map(String::from) else {
        return Err(http_error(StatusCode::BAD_REQUEST, BAD_URL));
    };
    let data = fetch_spec(c, &url).await?;
    let file = spec::parse(&data).map_err(|msg| http_error(StatusCode::BAD_REQUEST, &msg))?;
    let file = Spec::new(marshal::canonical(file.root()));
    spec::validate_spec(&file)
        .map_err(|e| http_error(StatusCode::BAD_REQUEST, &format!("invalid OpenAPI: {e}")))?;
    // Through JSON, as the stored documents are, so that equal documents compare equal.
    let file = from_json(&to_json(&file)).map_err(|e| server_error(&e))?;
    let base = match base {
        Some(raw) => Some(from_json(&raw).map_err(|e| server_error(&e))?),
        None => None,
    };
    let draft = draft.root().clone();
    let plan = spec_merge::plan(base.as_ref().map(Spec::root), &draft, file.root());
    let token = spec_merge::token(&[
        &url,
        &base.as_ref().map(to_json).unwrap_or_default(),
        &api.draft_spec,
        &to_json(&file),
    ]);
    Ok(Update {
        api,
        draft,
        file: file.root().clone(),
        plan,
        url,
        token,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct KeepIn {
    url: String,
    /// The file as last taken from that address; without it, edits can't be told apart.
    spec: Option<Value>,
}

/// Sets where the API came from, for one copied here from My workspace.
async fn keep(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: KeepIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (api, _) = match api_or_404(&c).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let base = input
        .spec
        .map(|v| to_json(&Spec::new(marshal::canonical(&v))));
    let saved =
        sqlx::query("UPDATE apis SET source_url=$2, source_spec=$3::text::jsonb WHERE id=$1::uuid")
            .bind(&api.id)
            .bind(source_url(&input.url).unwrap_or(""))
            .bind(base)
            .execute(&c.s.pool)
            .await;
    match saved {
        Ok(_) => write_json(StatusCode::OK, &json!({"saved": true})),
        Err(e) => server_error(&e),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CheckIn {
    /// A new source address; empty keeps the saved one.
    url: String,
}

async fn check(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: CheckIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let u = match update(&c, &input.url).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let places = spec_merge::places(&u.draft, &u.plan.merged);
    let changes = if places.is_empty() {
        vec![]
    } else {
        match sidecar::diff(Some(&u.draft), &u.plan.merged).await {
            Ok(list) => list,
            Err(e) => return server_error(&e),
        }
    };
    let up_to_date = places.is_empty();
    // The address is kept once the file at it has been read. With nothing to apply, the file is
    // also what later edits are told apart from.
    let base = up_to_date.then(|| to_json(&Spec::new(u.file.clone())));
    let saved = sqlx::query(
        "UPDATE apis SET source_url=$2, source_spec=COALESCE($3::text::jsonb, source_spec) WHERE id=$1::uuid",
    )
    .bind(&u.api.id)
    .bind(&u.url)
    .bind(base)
    .execute(&c.s.pool)
    .await;
    if let Err(e) = saved {
        return server_error(&e);
    }
    write_json(
        StatusCode::OK,
        &json!({
            "upToDate": up_to_date, "token": u.token, "changes": spec_merge::listed(changes, places),
            "overwritten": u.plan.overwritten, "editsKnown": u.plan.edits_known, "url": u.url,
        }),
    )
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ApplyIn {
    token: String,
}

async fn apply(mut c: Call) -> Response {
    if let Err(r) = c.require_edit() {
        return r;
    }
    let input: ApplyIn = match c.json().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let u = match update(&c, "").await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if input.token != u.token {
        return stale();
    }
    match save(&c, &u).await {
        Ok(true) => {}
        Ok(false) => return stale(),
        Err(e) => return server_error(&e),
    }
    c.audit_write("api.updated_from_source", "api", &u.api.id, &u.api.name)
        .await;
    write_json(StatusCode::OK, &json!({"applied": true}))
}

fn stale() -> Response {
    http_error(
        StatusCode::CONFLICT,
        "The file or the draft changed since you checked. Check for updates again.",
    )
}

/// False when the draft was edited while the file was being read.
async fn save(c: &Call, u: &Update) -> Result<bool, sqlx::Error> {
    let doc = Spec::new(u.plan.merged.clone());
    let base = spec::base_url(&doc);
    let version = spec::str_of(&doc.root()["info"], "version");
    let mut tx = c.s.pool.begin().await?;
    let done = sqlx::query(
        "UPDATE apis SET draft_spec=$3::text::jsonb, source_spec=$4::text::jsonb, base_url=$5,
                draft_version = CASE WHEN current_version='' AND $6 <> '' THEN $6 ELSE draft_version END,
                updated_at=now()
         WHERE id=$1::uuid AND draft_spec=$2::text::jsonb",
    )
    .bind(&u.api.id)
    .bind(&u.api.draft_spec)
    .bind(to_json(&doc))
    .bind(to_json(&Spec::new(u.file.clone())))
    .bind(&base)
    .bind(if version.is_empty() {
        String::new()
    } else {
        crate::core::normalize_version(&version)
    })
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    let names = crate::core::renamed(&Spec::new(u.draft.clone()), &doc, None);
    follow_names(&mut tx, &u.api.id, &names).await?;
    // New endpoints get a saved request; those of removed ones are left to their owner.
    sync_requests(&mut tx, c.ws(), &u.api.id, &doc, &base).await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::source_url;

    #[test]
    fn only_web_addresses_without_a_password_are_kept() {
        assert_eq!(
            source_url(" https://raw.example.com/a.yaml?token=1 "),
            Some("https://raw.example.com/a.yaml?token=1")
        );
        for bad in [
            "example.com/a.yaml",
            "ftp://example.com/a",
            "https://me:secret@example.com/a",
            "https:///a",
        ] {
            assert_eq!(source_url(bad), None, "{bad}");
        }
    }
}
