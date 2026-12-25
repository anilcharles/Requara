//! Go's SyncRequests (internal/api/apis.go): the saved requests made from an API's document. The
//! API routes use it when a spec is created, imported or changed, and the demo seed for its APIs.

use std::collections::HashSet;

use anyhow::Result;
use futures::future::BoxFuture;
use serde_json::Value;
use sqlx::PgConnection;

use crate::{
    core::{Renamed, requests_for},
    seed,
    spec::Spec,
};

/// Adds a saved request for every operation of the document that has none yet.
pub async fn sync_requests(
    conn: &mut PgConnection,
    ws: &str,
    api_id: &str,
    doc: &Spec,
    url_prefix: &str,
) -> Result<(), sqlx::Error> {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT operation_key FROM requests WHERE api_id=$1::uuid AND workspace_id=$2::uuid",
    )
    .bind(api_id)
    .bind(ws)
    .fetch_all(&mut *conn)
    .await?;
    let existing: HashSet<String> = keys.into_iter().collect();
    for nr in requests_for(doc, &existing, url_prefix) {
        sqlx::query(
            "INSERT INTO requests (workspace_id, api_id, folder, name, method, url, params, headers, body_mode, body, operation_key, sort)
             VALUES ($1::uuid,$2::uuid,$3,$4,$5,$6,$7::text::jsonb,$8::text::jsonb,$9,$10,$11,$12)",
        )
        .bind(ws)
        .bind(api_id)
        .bind(&nr.folder)
        .bind(&nr.name)
        .bind(&nr.method)
        .bind(&nr.url)
        .bind(serde_json::to_string(&nr.params).unwrap_or_default())
        .bind(serde_json::to_string(&nr.headers).unwrap_or_default())
        .bind(&nr.body_mode)
        .bind(&nr.body)
        .bind(&nr.operation_key)
        .bind(nr.sort as i32)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Renames the saved requests of endpoints that were renamed. One that someone gave a name of
/// its own keeps it.
pub async fn follow_names(
    conn: &mut PgConnection,
    api_id: &str,
    names: &[Renamed],
) -> Result<(), sqlx::Error> {
    for n in names {
        sqlx::query(
            "UPDATE requests SET name=$4 WHERE api_id=$1::uuid AND operation_key=$2 AND name=$3",
        )
        .bind(api_id)
        .bind(&n.key)
        .bind(&n.from)
        .bind(&n.to)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// [sync_requests] as the demo seed takes it.
pub struct SavedRequests;

impl seed::Syncer for SavedRequests {
    fn sync<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ws: &'a str,
        api_id: &'a str,
        doc: &'a Value,
        url_prefix: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let doc = Spec::new(doc.clone());
            Ok(sync_requests(conn, ws, api_id, &doc, url_prefix).await?)
        })
    }
}
