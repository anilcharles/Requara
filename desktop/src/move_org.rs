//! Move a local collection to the signed-in organization (#541, spec
//! design/proposals/2026-12-11-desktop-move-to-org.md).
//!
//! All or nothing: the collection is sent to the organization first, and the
//! copy on this Mac is removed only after that succeeded. If removing the
//! local copy then fails, the organization's copy is deleted again, so a
//! failed move leaves the local collection and nothing half-made on the
//! server. Secret values travel in the export (the local copy is deleted), so
//! the dialog says so before the person clicks Move.

use anyhow::Result;
use serde_json::{Value, json};

use crate::api::{Client, Imported};

/// The two server calls a move makes. `api::Client` implements it; the tests
/// use a fake.
pub trait OrgServer {
    /// Imports a collection (the body `POST /api/collections/import` takes).
    fn import(&self, body: Value) -> Result<Imported>;
    /// Deletes a collection, by its id on the server.
    fn delete_collection(&self, id: &str) -> Result<()>;
}

impl OrgServer for Client {
    fn import(&self, body: Value) -> Result<Imported> {
        self.import_collection(body)
    }

    fn delete_collection(&self, id: &str) -> Result<()> {
        Client::delete_collection(self, id)
    }
}

/// How a move ended when it did not succeed.
#[derive(Debug, PartialEq, Eq)]
pub enum MoveError {
    /// The organization refused or could not be reached. Nothing changed.
    Unchanged(String),
    /// The local copy could not be removed. The organization's copy was
    /// deleted again, so nothing changed.
    RolledBack(String),
    /// The local copy could not be removed, and the organization's copy could
    /// not be deleted either. Both copies exist: the id names the one on the
    /// server, so the person can delete it by hand.
    NotRolledBack { server_id: String, why: String },
}

/// What a move sends.
#[derive(Debug, Default)]
pub struct Parcel {
    /// The collection with everything its requests have, as the import's
    /// "requara" format: settings, attached files and secret values included.
    pub whole: String,
    /// The same as a Postman v2.1 file, for a server from before that format.
    pub postman: String,
    /// The names of the requests that a Postman file can't hold all of.
    pub cut: Vec<String>,
}

/// How a server from before the "requara" format refuses it.
const OLD_SERVER: &str = "format is postman, files or curl";

/// The body the import takes.
fn import_body(format: &str, data: &str) -> Value {
    json!({ "format": format, "data": data })
}

/// Why nothing is sent to an older server: these requests would lose something there, and the
/// copy on this Mac is deleted after a move.
fn too_old(cut: &[String]) -> String {
    let shown: Vec<String> = cut.iter().take(5).map(|n| format!("\"{n}\"")).collect();
    let more = match cut.len() - shown.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "the organization's server is an older version that would lose the settings, attached files or some auth fields of {}{more}. Update the server, or move the collection without them",
        shown.join(", ")
    )
}

/// Sends the collection to the organization and returns the server's id. The
/// local copy is not touched: the caller removes it once this succeeded. An
/// older server gets a Postman file, but only when that loses nothing.
pub fn send(server: &dyn OrgServer, parcel: &Parcel) -> Result<String, MoveError> {
    let made = match server.import(import_body("requara", &parcel.whole)) {
        Err(e) if format!("{e:#}").contains(OLD_SERVER) => {
            if !parcel.cut.is_empty() {
                return Err(MoveError::Unchanged(too_old(&parcel.cut)));
            }
            server.import(import_body("postman", &parcel.postman))
        }
        answer => answer,
    }
    .map_err(|e| MoveError::Unchanged(format!("{e:#}")))?;
    made.id.ok_or_else(|| {
        MoveError::Unchanged("the organization didn't say which collection it made".into())
    })
}

/// The local copy could not be removed after `send`: the organization's copy
/// is deleted again, so the move changes nothing.
pub fn undo_send(server: &dyn OrgServer, server_id: &str, why: &str) -> MoveError {
    match server.delete_collection(server_id) {
        Ok(()) => MoveError::RolledBack(why.to_string()),
        Err(d) => MoveError::NotRolledBack {
            server_id: server_id.to_string(),
            why: format!("{why}; the organization's copy: {d:#}"),
        },
    }
}

/// Both steps in order, on one thread, as the tests check them: send, remove
/// the local copy with `remove_local`, and undo the send if that fails. The
/// app runs the two steps itself, the second on the UI thread.
#[cfg(test)]
pub fn move_collection(
    server: &dyn OrgServer,
    parcel: &Parcel,
    remove_local: impl FnOnce() -> Result<()>,
) -> Result<String, MoveError> {
    let server_id = send(server, parcel)?;
    match remove_local() {
        Ok(()) => Ok(server_id),
        Err(e) => Err(undo_send(server, &server_id, &format!("{e:#}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::cell::RefCell;

    /// A fake organization: records what it was asked, and fails when told to.
    #[derive(Default)]
    struct Fake {
        import_fails: bool,
        old: bool,
        delete_fails: bool,
        made_id: Option<String>,
        calls: RefCell<Vec<String>>,
    }

    impl OrgServer for Fake {
        fn import(&self, body: Value) -> Result<Imported> {
            self.calls.borrow_mut().push(format!(
                "import:{}",
                body["format"].as_str().unwrap_or_default()
            ));
            if self.import_fails {
                return Err(anyhow!("the server said no"));
            }
            if self.old && body["format"] == "requara" {
                return Err(anyhow!(OLD_SERVER));
            }
            Ok(Imported {
                id: self.made_id.clone().or(Some("col-1".into())),
                ..Default::default()
            })
        }

        fn delete_collection(&self, id: &str) -> Result<()> {
            self.calls.borrow_mut().push(format!("delete:{id}"));
            if self.delete_fails {
                return Err(anyhow!("delete refused"));
            }
            Ok(())
        }
    }

    #[test]
    fn a_move_that_works_keeps_the_organization_copy_and_removes_local() {
        let server = Fake::default();
        let mut removed = false;
        let id = move_collection(&server, &Parcel::default(), || {
            removed = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(id, "col-1");
        assert!(removed, "the local copy is removed after the import");
        assert_eq!(*server.calls.borrow(), ["import:requara"]);
    }

    #[test]
    fn a_refused_import_changes_nothing() {
        let server = Fake {
            import_fails: true,
            ..Default::default()
        };
        let mut removed = false;
        let err = move_collection(&server, &Parcel::default(), || {
            removed = true;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(err, MoveError::Unchanged(m) if m.contains("the server said no")));
        assert!(!removed, "the local copy stays");
        assert_eq!(
            *server.calls.borrow(),
            ["import:requara"],
            "nothing to delete"
        );
    }

    #[test]
    fn a_failed_local_removal_deletes_the_organization_copy_again() {
        let server = Fake::default();
        let err = move_collection(&server, &Parcel::default(), || {
            Err(anyhow!("the disk is full"))
        })
        .unwrap_err();
        assert!(matches!(err, MoveError::RolledBack(m) if m.contains("disk is full")));
        assert_eq!(
            *server.calls.borrow(),
            ["import:requara", "delete:col-1"],
            "the server copy is removed again"
        );
    }

    #[test]
    fn if_the_rollback_fails_the_person_is_told_which_copy_is_left() {
        let server = Fake {
            delete_fails: true,
            ..Default::default()
        };
        let err = move_collection(&server, &Parcel::default(), || {
            Err(anyhow!("the disk is full"))
        })
        .unwrap_err();
        match err {
            MoveError::NotRolledBack { server_id, why } => {
                assert_eq!(server_id, "col-1");
                assert!(why.contains("the disk is full") && why.contains("delete refused"));
            }
            other => panic!("expected NotRolledBack, got {other:?}"),
        }
    }

    #[test]
    fn an_answer_without_an_id_is_not_a_move() {
        struct NoId;
        impl OrgServer for NoId {
            fn import(&self, _: Value) -> Result<Imported> {
                Ok(Imported::default())
            }
            fn delete_collection(&self, _: &str) -> Result<()> {
                Ok(())
            }
        }
        let mut removed = false;
        let err = move_collection(&NoId, &Parcel::default(), || {
            removed = true;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(err, MoveError::Unchanged(_)));
        assert!(!removed);
    }

    /// #1102: an older server takes a Postman file, unless that would lose something.
    #[test]
    fn an_older_server_gets_only_what_a_postman_file_can_hold() {
        let server = Fake {
            old: true,
            ..Default::default()
        };
        move_collection(&server, &Parcel::default(), || Ok(())).unwrap();
        assert_eq!(*server.calls.borrow(), ["import:requara", "import:postman"]);

        server.calls.borrow_mut().clear();
        let parcel = Parcel {
            cut: vec!["Pay".into()],
            ..Default::default()
        };
        let err = move_collection(&server, &parcel, || panic!("the local copy stays")).unwrap_err();
        assert!(matches!(err, MoveError::Unchanged(m) if m.contains("\"Pay\"")));
        assert_eq!(*server.calls.borrow(), ["import:requara"]);
    }
}

/// Against a running dev server (#541): a throwaway collection with a secret
/// moves into the organization the key belongs to, and a move with a bad
/// address changes nothing. Run by hand with `REQUARA_LIVE_SERVER` and
/// `REQUARA_LIVE_KEY` (an API key, kept out of the repo); the local workspace
/// is in memory and saved only to a temp folder, never the app's data.
#[cfg(test)]
mod live {
    use super::*;
    use crate::api::Client;
    use crate::local::{Auth, RequestDoc};
    use crate::workspace::{Place, Workspace};

    const SECRET: &str = "live-secret-7f3a";

    fn throwaway() -> (Workspace, String) {
        let mut ws = Workspace::default();
        let c = ws.create_collection("Move e2e");
        let mut r = RequestDoc {
            id: "live-r1".into(),
            name: "Secret request".into(),
            method: "GET".into(),
            url: "https://example.test/x".into(),
            ..Default::default()
        };
        r.auth = Auth {
            kind: "basic".into(),
            username: "ana".into(),
            password: SECRET.into(),
            ..Default::default()
        };
        ws.add_request(
            &Place {
                collection: c.clone(),
                folder: None,
            },
            r,
        )
        .unwrap();
        (ws, c)
    }

    /// Deletes the test collection on the server, and the temp folder, when the
    /// test ends: also when an assertion fails part-way.
    struct Cleanup {
        client: Client,
        server_id: Option<String>,
        dir: std::path::PathBuf,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Some(id) = self.server_id.take() {
                let _ = self.client.delete_collection(&id);
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    #[ignore]
    fn a_live_move_moves_the_collection_and_the_secret_and_a_bad_address_changes_nothing() {
        let server = std::env::var("REQUARA_LIVE_SERVER").expect("REQUARA_LIVE_SERVER");
        let key = std::env::var("REQUARA_LIVE_KEY").expect("REQUARA_LIVE_KEY");
        let client = Client::new(&server, Some(key.clone())).unwrap();
        let (mut ws, c) = throwaway();
        let parcel = ws
            .move_part(&c, &["live-r1".to_string()], &[])
            .unwrap()
            .unwrap();

        // 1. A bad address: the move stops before anything is removed locally.
        let bad = Client::new("http://127.0.0.1:9", Some(key.clone())).unwrap();
        let before = ws.collections.clone();
        let err = send(&bad, &parcel).unwrap_err();
        assert!(matches!(err, MoveError::Unchanged(_)), "{err:?}");
        assert_eq!(ws.collections, before, "nothing changed locally");

        // 2. The real move: the organization takes the collection, the local
        // copy goes (saved to a temp folder only).
        let dir = std::env::temp_dir().join(format!("requara-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cleanup = Cleanup {
            client: client.clone(),
            server_id: None,
            dir: dir.clone(),
        };
        let server_id = send(&client, &parcel).expect("the move to the dev server");
        cleanup.server_id = Some(server_id.clone());
        ws.remove_part(&c, &["live-r1".to_string()], &[]);
        ws.save_to(&dir).unwrap();
        assert!(ws.collections.is_empty(), "the local copy is gone");

        // 3. The organization has the collection and the secret value.
        let (exported, _) = client.export_collection(&server_id, false).expect("export");
        let text = String::from_utf8_lossy(&exported);
        assert!(text.contains("Move e2e"), "the collection name arrived");
        let has_secret = text.contains(SECRET);
        println!(
            "LIVE: collection {server_id} on the server; secret value present in export: {has_secret}"
        );
        assert!(
            has_secret,
            "the secret value arrived (or the export redacts it: see the PR)"
        );

        // 4. The test collection is removed by `cleanup` when the test ends.
        drop(cleanup);
    }
}
