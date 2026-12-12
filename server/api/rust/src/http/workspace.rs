//! Go's authenticate, workspace step: which workspace the caller acts in. The
//! X-Workspace header names one of the caller's own memberships; without it,
//! the saved preference, then the first membership. A preference that names a
//! workspace the person has left falls back instead of locking them out.

use axum::http::{HeaderMap, StatusCode};
use sqlx::{PgPool, Row};

use super::identify::{Principal, Refusal};

/// Go's X-Workspace header, trimmed and lower-cased (a UUID).
pub fn wanted_workspace(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-workspace")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
}

/// Sets p.workspace_id and p.member_role as Go's authenticate does. Returns the
/// same refusals and texts as Go. no_workspace_ok is true for the paths that
/// work without a workspace (Go's noWorkspaceOK).
pub async fn resolve_workspace(
    pool: &PgPool,
    p: &mut Principal,
    headers: &HeaderMap,
    no_workspace_ok: bool,
) -> Result<(), Refusal> {
    if let Some(want) = wanted_workspace(headers) {
        let row = sqlx::query(
            "SELECT workspace_id::text AS workspace_id, role FROM members
             WHERE user_id = $1 AND workspace_id::text = $2",
        )
        .bind(&p.user_id)
        .bind(&want)
        .fetch_optional(pool)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Couldn't look up the workspace".to_string(),
            )
        })?;
        let Some(row) = row else {
            return Err((
                StatusCode::FORBIDDEN,
                "You're not a member of that workspace".into(),
            ));
        };
        set_membership(p, &row)?;
        return Ok(());
    }
    // A preference may name a workspace the person has since left.
    let pref = p
        .prefs
        .get("workspaceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let row = sqlx::query(
        "SELECT workspace_id::text AS workspace_id, role FROM members WHERE user_id = $1
         ORDER BY (workspace_id::text = $2) DESC, created_at LIMIT 1",
    )
    .bind(&p.user_id)
    .bind(&pref)
    .fetch_optional(pool)
    .await
    .unwrap_or(None);
    match row {
        Some(row) => set_membership(p, &row),
        None if no_workspace_ok => Ok(()),
        None => Err((
            StatusCode::FORBIDDEN,
            "You're not a member of any workspace".into(),
        )),
    }
}

fn set_membership(p: &mut Principal, row: &sqlx::postgres::PgRow) -> Result<(), Refusal> {
    let ws: Result<String, _> = row.try_get("workspace_id");
    let role: Result<String, _> = row.try_get("role");
    match (ws, role) {
        (Ok(ws), Ok(role)) => {
            p.workspace_id = ws;
            p.member_role = role;
            Ok(())
        }
        _ => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Couldn't look up the workspace".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn workspace_header_is_trimmed_and_lower_cased() {
        let mut h = HeaderMap::new();
        h.insert("x-workspace", HeaderValue::from_static("  AB-CD  "));
        assert_eq!(wanted_workspace(&h).as_deref(), Some("ab-cd"));
        let mut blank = HeaderMap::new();
        blank.insert("x-workspace", HeaderValue::from_static("   "));
        assert_eq!(wanted_workspace(&blank), None);
        assert_eq!(wanted_workspace(&HeaderMap::new()), None);
    }
}
