//! The host bridge: implements [`Backend`] over the `cms:host` imports.
//!
//! Only interfaces behind enabled features are referenced, so a module built
//! without `jobs` or `email` never imports those interfaces (S3).

#[cfg(feature = "email")]
use crate::bindings::cms::host::email;
#[cfg(feature = "http")]
use crate::bindings::cms::host::http_egress;
#[cfg(feature = "jobs")]
use crate::bindings::cms::host::jobs;
use crate::bindings::cms::host::{log, objects, settings, types as wit};
use crate::types::ObjectId;
use crate::{Backend, Ctx, Error, Result};

fn conv(e: wit::Error) -> Error {
    Error::new(e.code, e.message)
}

#[cfg(any(not(feature = "jobs"), not(feature = "email")))]
fn not_declared(capability: &str) -> Error {
    Error::new(
        "forbidden",
        format!("this module doesn't declare the `{capability}` capability"),
    )
}

struct Host<'a> {
    tx: &'a objects::Tx,
}

impl Backend for Host<'_> {
    fn get(&self, type_id: &str, id: &str) -> Result<Option<Vec<u8>>> {
        self.tx.get(type_id, id).map_err(conv)
    }
    fn count(&self, type_id: &str, filter: &[u8]) -> Result<u64> {
        self.tx.count(type_id, filter).map_err(conv)
    }
    fn find(&self, type_id: &str, filter: &[u8]) -> Result<Vec<Vec<u8>>> {
        let page = self.tx.find(type_id, filter).map_err(conv)?;
        crate::types::decode::<Vec<serde_json::Value>>(&page)
            .map(|items| items.iter().map(crate::types::encode_json).collect())
            .map_err(|e| Error::new("decode_failed", e))
    }
    fn create(&self, type_id: &str, data: &[u8]) -> Result<ObjectId> {
        self.tx.create(type_id, data).map_err(conv)
    }
    fn update(&self, type_id: &str, id: &str, patch: &[u8], expected_version: u32) -> Result<()> {
        self.tx
            .update(type_id, id, patch, expected_version)
            .map_err(conv)
    }
    fn delete(&self, type_id: &str, id: &str) -> Result<()> {
        self.tx.delete(type_id, id).map_err(conv)
    }
    fn delete_where(&self, type_id: &str, filter: &[u8]) -> Result<u64> {
        self.tx.delete_where(type_id, filter).map_err(conv)
    }
    #[cfg(feature = "jobs")]
    fn enqueue(&self, job: &str, payload: &[u8]) -> Result<()> {
        jobs::enqueue(job, payload, None).map_err(conv)
    }
    #[cfg(not(feature = "jobs"))]
    fn enqueue(&self, _job: &str, _payload: &[u8]) -> Result<()> {
        Err(not_declared("jobs"))
    }
    #[cfg(feature = "email")]
    fn send_email(&self, template: &str, to: &str, data: &[u8]) -> Result<()> {
        email::send(template, to, data).map_err(conv)
    }
    #[cfg(not(feature = "email"))]
    fn send_email(&self, _template: &str, _to: &str, _data: &[u8]) -> Result<()> {
        Err(not_declared("email:send"))
    }
    #[cfg(feature = "http")]
    fn http(&self, request: &[u8]) -> Result<Vec<u8>> {
        http_egress::fetch(request).map_err(conv)
    }
    fn setting(&self, key: &str) -> Option<Vec<u8>> {
        settings::get(key)
    }
    fn log(&self, level: u8, msg: &str) {
        log::emit(level, msg, &[]);
    }
    fn log_fields(&self, level: u8, msg: &str, fields: &[u8]) {
        log::emit(level, msg, fields);
    }
}

fn to_wit(e: Error) -> wit::Error {
    wit::Error {
        code: e.code,
        message: e.message,
        details: None,
    }
}

/// Runs one handler against the host transaction. The host commits on `Ok`.
pub fn run(
    inv: &wit::Invocation,
    tx: &objects::Tx,
    f: impl FnOnce(&Ctx<'_>) -> Result<Vec<u8>>,
) -> core::result::Result<Vec<u8>, wit::Error> {
    let host = Host { tx };
    let ctx = Ctx::new(&host, inv.user_id.clone(), inv.locale.clone(), inv.now_ms);
    f(&ctx).map_err(to_wit)
}

/// Runs an interceptor inside the caller's transaction. A handler error that
/// isn't a veto goes to the host as a veto coded `internal`, which the host
/// treats as a failure: the write is stopped either way.
pub fn run_interceptor(
    inv: &wit::Invocation,
    tx: &objects::Tx,
    f: impl FnOnce(&Ctx<'_>) -> Result<crate::Intercept<Vec<u8>>>,
) -> crate::bindings::exports::cms::guest::handlers::InterceptorOutcome {
    use crate::bindings::exports::cms::guest::handlers::InterceptorOutcome as Out;
    let host = Host { tx };
    let ctx = Ctx::new(&host, inv.user_id.clone(), inv.locale.clone(), inv.now_ms);
    match f(&ctx) {
        Ok(crate::Intercept::Proceed) => Out::Proceed,
        Ok(crate::Intercept::Enrich(bytes)) => Out::Enrich(bytes),
        Ok(crate::Intercept::Veto(e)) => Out::Veto(to_wit(e)),
        Err(e) => Out::Veto(wit::Error {
            code: "internal".into(),
            message: e.to_string(),
            details: None,
        }),
    }
}

/// Runs a query handler on a read-only snapshot.
pub fn run_read_only(
    inv: &wit::Invocation,
    f: impl FnOnce(&Ctx<'_>) -> Result<Vec<u8>>,
) -> core::result::Result<Vec<u8>, wit::Error> {
    let tx = objects::read_only();
    run(inv, &tx, f)
}
