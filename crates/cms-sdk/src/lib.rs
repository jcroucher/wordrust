//! `cms-sdk`: the only API a site module sees.
//!
//! Module code is plain synchronous Rust. It never touches WIT: on
//! `wasm32-wasip2` the SDK talks to the host through wit-bindgen; natively it
//! runs against an in-memory site ([`testing::MemSite`]) so `cargo test` works
//! without a host. `SDK.md` is the agent-facing reference.
//!
//! Capability APIs (`ctx.jobs()`, `ctx.email()`) exist only when the matching
//! Cargo feature is on; the builder turns features on from `module.toml`.

pub mod types;

#[cfg(target_arch = "wasm32")]
pub mod bindings;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub mod testing;

use serde::{Serialize, de::DeserializeOwned};
use types::{Filter, Object, ObjectId};

/// Macros: `#[cms::command("name@1")]`, `#[cms::query("name@1")]`,
/// `#[cms::on("event@1")]`, `#[cms::job("name")]` and `cms::export!{...}`.
pub mod cms {
    pub use cms_sdk_macros::{command, export, filter, interceptor, job, lifecycle, on, query};
}

pub mod prelude {
    #[cfg(feature = "email")]
    pub use crate::Email;
    #[cfg(feature = "http")]
    pub use crate::Http;
    #[cfg(feature = "jobs")]
    pub use crate::Jobs;
    pub use crate::cms;
    pub use crate::contracts::{AfterSave, BeforeSave, ContentDoc, NavItem, SeoMeta};
    pub use crate::types::{self, DateTime, Media, Object, ObjectId, Ref, Status, User};
    pub use crate::{Ctx, Error, Intercept, Objects, Result, Tx, ensure, err};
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

impl std::error::Error for Error {}

pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What an interceptor decides (extension-api §2.2). Returned as
/// `Result<Intercept<T>>`: an `Err` (say from `?` on a failed read) is not a
/// veto, but it still stops the write (it fails closed, as `internal`).
#[derive(Debug, Clone, PartialEq)]
pub enum Intercept<T> {
    /// Carry on unchanged.
    Proceed,
    /// Carry on with this replacement payload (same contract, same schema).
    Enrich(T),
    /// Stop the whole write with this domain error; it reaches the caller as is.
    Veto(Error),
}

/// Payloads of the contracts core provides.
pub mod contracts {
    use serde::{Deserialize, Serialize};

    /// Field values as sent: a create has every field it sets; an update only
    /// the fields that change.
    pub type Fields = serde_json::Map<String, serde_json::Value>;

    /// `content.before-save@1`: runs before a create or update is validated.
    /// Enrich by changing `data` (not `type`, `op`, `id`, or system fields
    /// such as `status`).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct BeforeSave<T = Fields> {
        #[serde(rename = "type")]
        pub type_id: String,
        /// `create` or `update`.
        pub op: String,
        /// The object's id; `None` for a create.
        pub id: Option<String>,
        pub data: T,
    }

    /// One link of `navigation.items.transform@1` (E08-08): a menu item or a
    /// fallback page link. `path` is a site path (`/about`), a fragment, an
    /// http(s) URL or a `mailto:` address; anything else makes core skip the
    /// filter. At most three levels and 200 items.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct NavItem {
        pub title: String,
        pub path: String,
        #[serde(default)]
        pub children: Vec<NavItem>,
    }

    impl NavItem {
        /// A top-level link with no children.
        pub fn link(title: impl Into<String>, path: impl Into<String>) -> Self {
            Self {
                title: title.into(),
                path: path.into(),
                children: Vec::new(),
            }
        }
    }

    /// `seo.meta.transform@1` (E08-08): a page's search and share metadata.
    /// `image` passes through untouched (a filter can't change it);
    /// `canonical` is an absolute http(s) URL or `None`; `kind` is `website` or
    /// `article`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct SeoMeta {
        pub title: String,
        pub description: String,
        pub canonical: Option<String>,
        pub noindex: bool,
        #[serde(rename = "type")]
        pub kind: String,
        pub image: serde_json::Value,
    }

    /// `render.content.transform@1` (E16c-13): an item's rich text before it
    /// renders. Change `doc` (a rich-text document); `type_id` and `field`
    /// say whose it is and can't change.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ContentDoc {
        #[serde(rename = "type")]
        pub type_id: String,
        pub field: String,
        pub doc: serde_json::Value,
    }

    /// `content.after-save@1`: runs once the object is written, in the same
    /// transaction. It can veto (rolling the write back) but not enrich.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct AfterSave<T = Fields> {
        #[serde(rename = "type")]
        pub type_id: String,
        pub op: String,
        pub id: String,
        /// The object as saved.
        pub object: T,
    }
}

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
    fn delete(&self, type_id: &str, id: &str) -> Result<()>;
    fn delete_where(&self, type_id: &str, filter: &[u8]) -> Result<u64>;
    fn enqueue(&self, job: &str, payload: &[u8]) -> Result<()>;
    fn send_email(&self, template: &str, to: &str, data: &[u8]) -> Result<()>;
    /// An encoded [`types::HttpRequest`] in, an encoded [`types::HttpResponse`] out.
    fn http(&self, request: &[u8]) -> Result<Vec<u8>> {
        let _ = request;
        Err(Error::new(
            "forbidden",
            "this module doesn't declare an `http:<host>` capability",
        ))
    }
    fn setting(&self, key: &str) -> Option<Vec<u8>>;
    fn log(&self, level: u8, msg: &str);
    /// A log line with structured fields (a CBOR map).
    fn log_fields(&self, level: u8, msg: &str, fields: &[u8]) {
        let _ = fields;
        self.log(level, msg);
    }
    /// Native backends snapshot here; the wasm host owns the real transaction.
    fn tx_begin(&self) {}
    fn tx_end(&self, _commit: bool) {}
}

/// Per-invocation context handed to every handler.
pub struct Ctx<'a> {
    backend: &'a dyn Backend,
    user_id: Option<String>,
    locale: String,
    now_ms: u64,
}

impl<'a> Ctx<'a> {
    #[doc(hidden)]
    pub fn new(
        backend: &'a dyn Backend,
        user_id: Option<String>,
        locale: impl Into<String>,
        now_ms: u64,
    ) -> Self {
        Self {
            backend,
            user_id,
            locale: locale.into(),
            now_ms,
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

    /// The invocation's clock (Unix epoch milliseconds), fixed for the whole call.
    pub fn now(&self) -> types::DateTime {
        self.now_ms as types::DateTime
    }

    /// Runs `f` inside the invocation's transaction. Returning `Err` rolls back
    /// every write made through `tx`, including enqueued jobs and emails.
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
            tx: Tx {
                backend: self.backend,
            },
            _t: core::marker::PhantomData,
        }
    }

    /// Background jobs. Enqueueing is transactional: a rolled-back invocation
    /// enqueues nothing. Needs the `jobs` capability.
    #[cfg(feature = "jobs")]
    pub fn jobs(&self) -> Jobs<'_> {
        Jobs {
            backend: self.backend,
        }
    }

    /// Transactional email: sent after commit. Needs the `email:send` capability.
    #[cfg(feature = "email")]
    pub fn email(&self) -> Email<'_> {
        Email {
            backend: self.backend,
        }
    }

    /// Outbound HTTPS to the hosts the module's `http:<host>` capabilities
    /// name. Not transactional: a request is sent even if the invocation then
    /// rolls back, so prefer making requests from jobs.
    #[cfg(feature = "http")]
    pub fn http(&self) -> Http<'_> {
        Http {
            backend: self.backend,
        }
    }

    /// One of this module's settings (declared under `[settings]` in module.toml),
    /// or `None` when it has no value and no default.
    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.backend
            .setting(key)
            .map(|b| decode_obj(&b))
            .transpose()
    }

    pub fn log(&self, msg: &str) {
        self.backend.log(2, msg);
    }

    pub fn warn(&self, msg: &str) {
        self.backend.log(3, msg);
    }

    /// A log line with structured fields (`fields` serialises to a map, e.g.
    /// a struct): searchable in the admin's log view, attributed to the module.
    pub fn log_with<T: Serialize>(&self, msg: &str, fields: &T) {
        self.backend.log_fields(
            2,
            msg,
            &__private::encode_payload(fields).unwrap_or_default(),
        );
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

    /// Objects matching `filter` (at most 1,000; the host refuses more).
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

    /// Deletes one object (editorial types go to the trash; records are soft-deleted).
    pub fn delete<T: Object>(&self, id: &str) -> Result<()> {
        self.backend.delete(T::TYPE_ID, id)
    }

    /// Deletes matching objects (at most 1,000); returns how many.
    pub fn delete_where<T: Object, V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        self.backend
            .delete_where(T::TYPE_ID, &types::encode(&filter))
    }
}

/// `ctx.objects::<T>()`: the [`Tx`] operations for one type.
pub struct Objects<'a, T> {
    tx: Tx<'a>,
    _t: core::marker::PhantomData<fn() -> T>,
}

impl<T: Object> Objects<'_, T> {
    pub fn get(&self, id: &str) -> Result<Option<T>>
    where
        T: DeserializeOwned,
    {
        self.tx.get(id)
    }
    pub fn find<V: Serialize>(&self, filter: Filter<T, V>) -> Result<Vec<T>>
    where
        T: DeserializeOwned,
    {
        self.tx.find(filter)
    }
    pub fn count<V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        self.tx.count(filter)
    }
    pub fn delete_where<V: Serialize>(&self, filter: Filter<T, V>) -> Result<u64> {
        self.tx.delete_where(filter)
    }
}

#[cfg(feature = "jobs")]
pub struct Jobs<'a> {
    backend: &'a dyn Backend,
}

#[cfg(feature = "jobs")]
impl Jobs<'_> {
    /// Queues job `name` (declared under `[jobs]` in module.toml) with `payload`.
    /// It runs after commit, through this module's `#[cms::job(name)]` handler.
    pub fn enqueue<P: Serialize + ?Sized>(&self, name: &str, payload: &P) -> Result<()> {
        self.backend.enqueue(name, &types::encode(payload))
    }
}

#[cfg(feature = "email")]
pub struct Email<'a> {
    backend: &'a dyn Backend,
}

#[cfg(feature = "email")]
impl Email<'_> {
    /// Sends email `template` to `to` with `data` as the template context.
    /// Delivered after commit; nothing is sent if the invocation rolls back.
    pub fn send<D: Serialize + ?Sized>(&self, template: &str, to: &str, data: &D) -> Result<()> {
        self.backend.send_email(template, to, &types::encode(data))
    }
}

#[cfg(feature = "http")]
pub struct Http<'a> {
    backend: &'a dyn Backend,
}

#[cfg(feature = "http")]
impl Http<'_> {
    /// Sends `request`. A 4xx or 5xx is still `Ok`: check `status`. Redirects
    /// aren't followed.
    pub fn send(&self, request: &types::HttpRequest) -> Result<types::HttpResponse> {
        let bytes = self.backend.http(&types::encode(request))?;
        types::decode(&bytes).map_err(|e| Error::new("decode_failed", e))
    }

    pub fn get(&self, url: &str) -> Result<types::HttpResponse> {
        self.send(&types::HttpRequest {
            method: "GET".into(),
            url: url.into(),
            ..Default::default()
        })
    }

    /// POSTs `body` as JSON.
    pub fn post_json<B: Serialize + ?Sized>(
        &self,
        url: &str,
        body: &B,
    ) -> Result<types::HttpResponse> {
        self.send(&types::HttpRequest {
            method: "POST".into(),
            url: url.into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(body)
                .map_err(|e| Error::new("encode_failed", e.to_string()))?,
            ..Default::default()
        })
    }
}

/// Glue used by the macro expansions.
#[doc(hidden)]
pub mod __private {
    pub use crate::types::{decode, encode};
    use crate::{Error, Result};

    pub fn decode_input<T: for<'de> serde::Deserialize<'de>>(bytes: &[u8]) -> Result<T> {
        decode(bytes).map_err(|e| Error::new("invalid_input", e))
    }

    /// Encodes a payload core reads as JSON (filter outputs, interceptor
    /// enrichments): through `serde_json`, so a JSON `null` stays `null`
    /// rather than becoming the empty array minicbor-serde writes for unit.
    pub fn encode_payload<T: serde::Serialize>(v: &T) -> Result<Vec<u8>> {
        let json = serde_json::to_value(v).map_err(|e| Error::new("internal", e.to_string()))?;
        Ok(crate::types::encode_json(&json))
    }

    /// An interceptor's decision with its payload encoded.
    pub fn encode_intercept<T: serde::Serialize>(
        out: crate::Intercept<T>,
    ) -> Result<crate::Intercept<Vec<u8>>> {
        Ok(match out {
            crate::Intercept::Proceed => crate::Intercept::Proceed,
            crate::Intercept::Enrich(v) => crate::Intercept::Enrich(encode_payload(&v)?),
            crate::Intercept::Veto(e) => crate::Intercept::Veto(e),
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub use crate::wasm::{
        run as wasm_run, run_interceptor as wasm_run_interceptor,
        run_read_only as wasm_run_read_only,
    };
}

#[cfg(test)]
mod payload_tests {
    use serde_json::{Value, json};

    /// Filter outputs and enrichments keep JSON `null` (plain `encode` writes
    /// an empty array), so a cleared field or a missing share image survives.
    #[test]
    fn payloads_keep_json_null() {
        let meta = crate::contracts::SeoMeta {
            title: "T".into(),
            description: String::new(),
            canonical: None,
            noindex: false,
            kind: "website".into(),
            image: Value::Null,
        };
        let back: Value =
            crate::types::decode(&crate::__private::encode_payload(&meta).unwrap()).unwrap();
        assert_eq!(back["image"], Value::Null);
        assert_eq!(back["canonical"], Value::Null);
        let fields = json!({ "capacity": null, "title": "x" });
        let back: Value =
            crate::types::decode(&crate::__private::encode_payload(&fields).unwrap()).unwrap();
        assert_eq!(back, fields);
    }
}
