//! Command and query permissions (the `permission` key of a contract).
//!
//! `public` lets anyone call; `authenticated` needs a signed-in user; `author`,
//! `editor` and `admin` need at least that role. Any other name (such as
//! `events.manage`) needs an editor until named permission sets arrive with
//! E02-05 [I].

use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Public,
    Authenticated,
    AtLeast(Role),
}

impl Permission {
    pub fn parse(name: &str) -> Self {
        match name {
            "public" => Permission::Public,
            "authenticated" => Permission::Authenticated,
            "author" => Permission::AtLeast(Role::Author),
            "editor" => Permission::AtLeast(Role::Editor),
            "admin" => Permission::AtLeast(Role::Admin),
            _ => Permission::AtLeast(Role::Editor),
        }
    }

    /// Checked by core before any guest code runs.
    pub fn check(self, user: Option<&AuthUser>) -> ApiResult<()> {
        self.check_role(user.map(|u| u.role))
    }

    /// [`Permission::check`] for a caller known only by role (`None` is
    /// anonymous): MCP personal access tokens, which act with an effective role.
    pub fn check_role(self, role: Option<Role>) -> ApiResult<()> {
        match (self, role) {
            (Permission::Public, _) => Ok(()),
            (_, None) => Err(ApiError::unauthorized()),
            (Permission::Authenticated, Some(_)) => Ok(()),
            (Permission::AtLeast(min), Some(r)) if rank(r) >= rank(min) => Ok(()),
            (Permission::AtLeast(_), Some(_)) => {
                Err(ApiError::forbidden("Your role can't do this."))
            }
        }
    }
}

/// Orders roles: subscriber < author < editor < admin.
pub fn rank(role: Role) -> u8 {
    match role {
        Role::Subscriber => 0,
        Role::Author => 1,
        Role::Editor => 2,
        Role::Admin => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn user(role: Role) -> AuthUser {
        AuthUser {
            id: Uuid::now_v7(),
            email: "u@example.com".into(),
            display_name: "U".into(),
            role,
            csrf_token: String::new(),
            session_id: String::new(),
            stepped_up_at: None,
        }
    }

    #[test]
    fn checks() {
        assert!(Permission::parse("public").check(None).is_ok());
        assert!(Permission::parse("authenticated").check(None).is_err());
        assert!(
            Permission::parse("authenticated")
                .check(Some(&user(Role::Author)))
                .is_ok()
        );
        assert!(
            Permission::parse("editor")
                .check(Some(&user(Role::Author)))
                .is_err()
        );
        assert!(
            Permission::parse("editor")
                .check(Some(&user(Role::Admin)))
                .is_ok()
        );
        assert!(
            Permission::parse("events.manage")
                .check(Some(&user(Role::Author)))
                .is_err()
        );
        assert!(
            Permission::parse("events.manage")
                .check(Some(&user(Role::Editor)))
                .is_ok()
        );
    }
}
