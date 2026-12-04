//! `cms-sdk`: the only API a site module sees.
//!
//! Module code is plain synchronous Rust. It never touches WIT: on
//! `wasm32-wasip2` the SDK talks to the host through wit-bindgen; natively it
//! runs against an in-memory site ([`testing::MemSite`]) so `cargo test` works
//! without a host. See `SDK.md` for the agent-facing reference.

pub mod types;

#[cfg(target_arch = "wasm32")]
pub mod bindings;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub mod testing;

use serde::{Serialize, de::DeserializeOwned};
use types::{Filter, Object, ObjectId};

/// Macros: `#[cms::command("name@1")]`, `#[cms::on("event@1")]`, `cms::export!{...}`.
pub mod cms {
    pub use cms_sdk_macros::{command, export, on};
}

pub mod prelude {
    pub use crate::cms;
    pub use crate::types::{self, DateTime, Object, ObjectId, Ref, Status, User};
    pub use crate::{Ctx, Error, Jobs, Objects, Result, Tx, ensure, err};
    pub use serde::{Deserialize, Serialize};
}

/// A typed domain error. `code` is stable and machine-readable
/// (`not_found`, `forbidden`, `event_full`, ...); `message` is safe to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

pub type Result<T, E = Error> = core::result::Result<T, E>;

/// `err!("not_found")` or `err!("not_found", "event {} does not exist", id)`.
#[macro_export]
macro_rules! err {
    ($code:expr) => {
        $crate::Error::new($code, $code)
    };
    ($code:expr, $($fmt:tt)+) => {
        $crate::Error::new($code, format!($($fmt)+))
    };
}

/// `ensure!(cond, "event_full")` returns `Err(err!(...))` when `cond` is false.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $code:expr) => {
        if !($cond) {
            return Err($crate::err!($code));
        }
    };
    ($cond:expr, $code:expr, $($fmt:tt)+) => {
        if !($cond) {
            return Err($crate::err!($code, $($fmt)+));
        }
    };
}

/// What the SDK needs from wherever it runs. Implemented by the wasm host
/// bridge and by [`testing::MemSite`]. Not part of the module-facing API.
#[doc(hidden)]
pub trait Backend {
    fn get(&self, type_id: &str, id: &str) -> Result<Option<Vec<u8>>>;
    fn count(&self, type_id: &str, filter: &[u8]) -> Result<u64>;
    fn find(&self, type_id: &str, filter: &[u8]) -> Result<Vec<Vec<u8>>>;
    fn create(&self, type_id: &str, data: &[u8]) -> Result<ObjectId>;
    fn update(&self, type_id: &str, id: &str, patch: &[u8], expected_version: u32) -> Result<()>;
    fn delete_where(&self, type_id: &str, filter: &[u8]) -> Result<u64>;
    fn enqueue(&self, job: &str, payload: &[u8]) -> Result<()>;
    fn log(&self, level: u8, msg: &str);
    /// Native backends snapshot here; the wasm host owns the real transaction.
    fn tx_begin(&self) {}
    fn tx_end(&self, _commit: bool) {}
}

/// Per-invocation context handed to every handler.
pub struct Ctx<'a> {
    backend: &'a dyn Backend,
    user_id: Option<String>,
    locale: String,
}

impl<'a> Ctx<'a> {
    #[doc(hidden)]
    pub fn new(
        backend: &'a dyn Backend,
        user_id: Option<String>,
        locale: impl Into<String>,
    ) -> Self {
        Self {
            backend,
            user_id,
            locale: locale.into(),
        }
    }

    /// The signed-in user, or `Err(unauthenticated)`.
    pub fn user_id(&self) -> Result<ObjectId> {
        self.user_id
            .clone()
            .ok_or_else(|| err!("unauthenticated", "sign in first"))
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Runs `f` inside the invocation's transaction. Returning `Err` rolls back
    /// every write made through `tx`, including enqueued jobs.
    pub fn tx<R>(&self, f: impl FnOnce(&Tx<'_>) -> Result<R>) -> Result<R> {
        self.backend.tx_begin();
        let out = f(&Tx {
            backend: self.backend,
        });
        self.backend.tx_end(out.is_ok());
        out
    }

    /// Typed access to one object type outside an explicit `tx` block.
    pub fn objects<T: Object>(&self) -> Objects<'_, T> {
        Objects {
            backend: self.backend,
            _t: core::marker::PhantomData,
        }
    }

    /// Background jobs. Enqueueing is transactional: a rolled-back invocation enqueues nothing.
    /// Needs the `jobs` capability (SDK feature `jobs`).
    #[cfg(feature = "jobs")]
    pub fn jobs(&self) -> Jobs<'_> {
        Jobs {
            backend: self.backend,
        }
    }

    pub fn log(&self, msg: &str) {
        self.backend.log(2, msg);
    }
}

/// Typed reads and writes inside the invocation transaction.
pub struct Tx<'a> {
    backend: &'a dyn Backend,
}

fn decode_obj<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    types::decode(bytes).map_err(|e| err!("decode_failed", "{e}"))
}

impl Tx<'_> {
    /// Fetches one object by id; `None` if it doesn't exist or isn't visible.
    pub fn get<T: Object + DeserializeOwned>(&self, id: &str) -> Result<Option<T>> {
        self.backend
            .get(T::TYPE_ID, id)?
            .map(|b| decode_obj(&b))
            .transpose()
    }

    /// Counts objects matching `filter`.
    pub fn count<T: Object, V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        self.backend.count(T::TYPE_ID, &types::encode(&filter))
    }

    /// All objects matching `filter` (bounded by the host).
    pub fn find<T: Object + DeserializeOwned, V: Serialize>(
        &self,
        filter: Filter<T, V>,
    ) -> Result<Vec<T>> {
        self.backend
            .find(T::TYPE_ID, &types::encode(&filter))?
            .iter()
            .map(|b| decode_obj(b))
            .collect()
    }

    /// Creates an object and returns its new id. The `id` and `version` you pass are ignored.
    pub fn create<T: Object + Serialize>(&self, value: &T) -> Result<ObjectId> {
        self.backend.create(T::TYPE_ID, &types::encode(value))
    }

    /// Partial update with optimistic locking: fails with `conflict` if the stored
    /// version isn't `expected_version`.
    pub fn update<T: Object, P: Serialize>(
        &self,
        id: &str,
        patch: &P,
        expected_version: u32,
    ) -> Result<()> {
        self.backend
            .update(T::TYPE_ID, id, &types::encode(patch), expected_version)
    }

    /// Deletes matching objects; returns how many.
    pub fn delete_where<T: Object, V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        self.backend
            .delete_where(T::TYPE_ID, &types::encode(&filter))
    }
}

/// `ctx.objects::<T>()`: the same operations as [`Tx`], for one type.
pub struct Objects<'a, T> {
    backend: &'a dyn Backend,
    _t: core::marker::PhantomData<fn() -> T>,
}

impl<T: Object> Objects<'_, T> {
    pub fn delete_where<V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        Tx {
            backend: self.backend,
        }
        .delete_where(filter)
    }
    pub fn count<V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        Tx {
            backend: self.backend,
        }
        .count(filter)
    }
}

pub struct Jobs<'a> {
    backend: &'a dyn Backend,
}

impl Jobs<'_> {
    /// Queues job `name` with a CBOR-encoded `payload`. Delivered after commit.
    pub fn enqueue<P: Serialize + ?Sized>(&self, name: &str, payload: &P) -> Result<()> {
        self.backend.enqueue(name, &types::encode(payload))
    }
}

/// Glue used by the `#[cms::command]` / `#[cms::on]` / `cms::export!` expansions.
#[doc(hidden)]
pub mod __private {
    pub use crate::types::{decode, encode};
    use crate::{Ctx, Error, Result};

    pub fn decode_input<T: for<'de> serde::Deserialize<'de>>(bytes: &[u8]) -> Result<T> {
        decode(bytes).map_err(|e| Error::new("invalid_input", e))
    }

    pub type Handler = fn(&Ctx<'_>, &[u8]) -> Result<Vec<u8>>;

    #[cfg(target_arch = "wasm32")]
    pub use crate::wasm::run as wasm_run;
}
