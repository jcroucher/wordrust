//! Authentication and authorisation: argon2id passwords, DB sessions with CSRF
//! tokens, a login rate limiter, and the roles: the three slice roles plus
//! `subscriber`, the role self-registration gives (E02-08).

pub mod extract;
pub mod limiter;
pub mod password;
pub mod rate;
pub mod session;
pub mod step_up;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use extract::AuthUser;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Editor,
    Author,
    /// A registered site member: may sign in, call `public`/`authenticated`
    /// module commands and queries, and nothing in the admin.
    Subscriber,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Editor => "editor",
            Role::Author => "author",
            Role::Subscriber => "subscriber",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "admin" => Some(Role::Admin),
            "editor" => Some(Role::Editor),
            "author" => Some(Role::Author),
            "subscriber" => Some(Role::Subscriber),
            _ => None,
        }
    }

    /// Whether this role may create objects of `type_id`.
    /// Authors write posts only; editors and admins write everything.
    pub fn can_create(self, type_id: &str) -> bool {
        match self {
            Role::Admin | Role::Editor => true,
            Role::Author => type_id == "core.article",
            Role::Subscriber => false,
        }
    }

    /// Whether this role may change an existing object owned by `owner`.
    pub fn can_edit(self, user: Uuid, type_id: &str, owner: Option<Uuid>) -> bool {
        match self {
            Role::Admin | Role::Editor => true,
            Role::Author => type_id == "core.article" && owner == Some(user),
            Role::Subscriber => false,
        }
    }

    /// Whether this role may change the metadata of a media item uploaded by `owner`.
    /// Authors may edit only their own uploads; editors and admins edit any.
    pub fn can_edit_media(self, user: Uuid, owner: Option<Uuid>) -> bool {
        match self {
            Role::Admin | Role::Editor => true,
            Role::Author => owner == Some(user),
            Role::Subscriber => false,
        }
    }

    /// Whether this role uses the admin (everyone but subscribers).
    pub fn is_staff(self) -> bool {
        !matches!(self, Role::Subscriber)
    }

    /// Whether this role may manage terms and other shared content.
    pub fn can_manage_terms(self) -> bool {
        matches!(self, Role::Admin | Role::Editor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authors_edit_only_their_own_posts() {
        let me = Uuid::now_v7();
        let other = Uuid::now_v7();
        assert!(Role::Author.can_edit(me, "core.article", Some(me)));
        assert!(!Role::Author.can_edit(me, "core.article", Some(other)));
        assert!(!Role::Author.can_edit(me, "core.page", Some(me)));
        assert!(!Role::Author.can_create("core.page"));
        assert!(Role::Editor.can_edit(me, "core.page", Some(other)));
    }

    #[test]
    fn authors_edit_only_their_own_media() {
        let me = Uuid::now_v7();
        let other = Uuid::now_v7();
        assert!(Role::Author.can_edit_media(me, Some(me)));
        assert!(!Role::Author.can_edit_media(me, Some(other)));
        assert!(!Role::Author.can_edit_media(me, None));
        assert!(Role::Editor.can_edit_media(me, Some(other)));
    }

    #[test]
    fn subscribers_write_nothing() {
        let me = Uuid::now_v7();
        assert_eq!(Role::parse("subscriber"), Some(Role::Subscriber));
        assert_eq!(Role::Subscriber.as_str(), "subscriber");
        assert!(!Role::Subscriber.can_create("core.article"));
        assert!(!Role::Subscriber.can_edit(me, "core.article", Some(me)));
        assert!(!Role::Subscriber.can_edit_media(me, Some(me)));
        assert!(!Role::Subscriber.can_manage_terms());
        assert!(!Role::Subscriber.is_staff());
        assert!(Role::Author.is_staff());
    }
}
