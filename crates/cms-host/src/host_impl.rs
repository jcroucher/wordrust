//! The `cms:host` interfaces (E09-06).
//!
//! Object calls go through `cms-core`'s objects service on the invocation's
//! transaction, so validation, revisions, the audit log, routes and the event
//! outbox behave exactly as they do for the admin. Each call runs inside a
//! savepoint: a failed write (a unique violation, say) is undone on its own and
//! the guest can carry on, because Postgres would otherwise refuse every later
//! statement in the transaction.
//!
//! A serialization failure is different: the whole transaction is doomed, so
//! the call traps and the host re-runs the invocation from the start (S3).

//!
//! The functions are written once (`host_impl_body.rs`) and compiled for each
//! supported WIT major (E09-13): the majors' generated traits and types are
//! distinct, but while their interfaces match, so do the implementations. A
//! major that changes an interface overrides just that part.

pub(crate) mod v1 {
    use crate::bindings::v1::cms;
    use crate::bindings::v1::cms::host::types::Error as WitError;
    include!("host_impl_body.rs");
}

#[cfg(feature = "wit-v2-preview")]
pub(crate) mod v2 {
    use crate::bindings::v2::cms;
    use crate::bindings::v2::cms::host::types::Error as WitError;
    include!("host_impl_body.rs");
}
