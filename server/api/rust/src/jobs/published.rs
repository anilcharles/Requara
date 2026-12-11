//! The published worker (internal/jobs/jobs.go publishedWorker): one email for each member of
//! the workspace who has not opted out of "notifyPublished".

use anyhow::Result;
use sqlx::PgPool;

use super::{
    args::{EmailArgs, KIND_EMAIL, PublishedArgs},
    queue,
};

/// The subject of the email for a published API version.
pub fn subject(a: &PublishedArgs) -> String {
    format!("{} {} published", a.api_name, a.version)
}

/// The body of the email: the version, its changes and the docs link.
pub fn body(a: &PublishedArgs) -> String {
    let changes = a.changes.as_deref().unwrap_or(&[]).join("\n- ");
    format!(
        "{} {} is live.\n\nChanges:\n- {changes}\n\nDocs: {}\n",
        a.api_name, a.version, a.docs_url
    )
}

/// Queues one email for each member who wants it. Each email is its own job, as in Go, but
/// the member list and every insert share one transaction: a failure part way leaves nothing
/// queued, so the retry does not send the first members the email a second time.
pub async fn run(pool: &PgPool, a: &PublishedArgs) -> Result<()> {
    let mut tx = pool.begin().await?;
    let emails: Vec<String> = sqlx::query_scalar(
        "SELECT u.email FROM members m JOIN users u ON u.id = m.user_id \
         WHERE m.workspace_id = $1::text::uuid AND COALESCE((u.prefs->>'notifyPublished')::bool, true)",
    )
    .bind(&a.workspace_id)
    .fetch_all(&mut *tx)
    .await?;
    let (subject, body) = (subject(a), body(a));
    for to in emails {
        let args = EmailArgs {
            to,
            subject: subject.clone(),
            body: body.clone(),
        };
        queue::insert(&mut *tx, KIND_EMAIL, &args).await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Cases {
        published: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        args: PublishedArgs,
        subject: String,
        body: String,
    }

    /// The subject and body are the Go fixtures' bytes, with and without changes.
    #[test]
    fn subject_and_body_match_the_go_bytes() {
        let cases: Cases =
            serde_json::from_str(include_str!("../../fixtures/jobs/cases.json")).unwrap();
        assert_eq!(cases.published.len(), 2);
        for c in cases.published {
            assert_eq!(subject(&c.args), c.subject);
            assert_eq!(body(&c.args), c.body);
        }
    }
}
