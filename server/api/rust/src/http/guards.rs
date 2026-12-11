//! The guards of internal/api/server.go, as checks on a Principal. A handler
//! calls the check it needs and returns the refusal when there is one.

use axum::http::StatusCode;

use super::identify::{Principal, Refusal};

/// Go's adminOnly: instance admins through a session, or admin tokens. API keys
/// never work here, whatever their scope.
pub fn admin_only(p: &Principal) -> Result<(), Refusal> {
    if p.key_scopes.is_some() {
        return Err((
            StatusCode::FORBIDDEN,
            "API keys can't use the admin API; use an admin token".into(),
        ));
    }
    if !p.is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            "Only instance admins can do this. Admins are listed in REQUARA_ADMIN_EMAILS on the server.".into(),
        ));
    }
    Ok(())
}

/// Go's sessionOnly: only cookie or desktop sessions, not API keys.
pub fn session_only(p: &Principal) -> Result<(), Refusal> {
    if p.session_hash.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            "Manage keys and sessions from the Requara app, not with an API key".into(),
        ));
    }
    Ok(())
}

/// Go's requireEdit: owners and editors may change a workspace.
pub fn require_edit(p: &Principal) -> Result<(), Refusal> {
    if !p.can_edit() {
        return Err((
            StatusCode::FORBIDDEN,
            "You have view-only access to this workspace".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_only_members_cannot_edit() {
        let p = Principal {
            member_role: "viewer".into(),
            ..Default::default()
        };
        assert_eq!(require_edit(&p).unwrap_err().0, StatusCode::FORBIDDEN);
        let p = Principal {
            member_role: "editor".into(),
            ..Default::default()
        };
        assert!(require_edit(&p).is_ok());
    }

    #[test]
    fn api_keys_are_not_admin_and_not_session_only() {
        let p = Principal {
            key_scopes: Some(vec!["full access".into()]),
            is_admin: true,
            ..Default::default()
        };
        assert_eq!(
            admin_only(&p).unwrap_err().1,
            "API keys can't use the admin API; use an admin token"
        );
        assert_eq!(session_only(&p).unwrap_err().0, StatusCode::FORBIDDEN);
    }
}
