//! The host bridge: implements [`Backend`] over the `cms:host` imports.

#[cfg(feature = "jobs")]
use crate::bindings::cms::host::jobs;
use crate::bindings::cms::host::{log, objects::Tx as WitTx, types as wit};
use crate::types::ObjectId;
use crate::{Backend, Ctx, Error, Result};

fn conv(e: wit::Error) -> Error {
    Error::new(e.code, e.message)
}

struct Host<'a> {
    tx: &'a WitTx,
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
    fn delete_where(&self, type_id: &str, filter: &[u8]) -> Result<u64> {
        self.tx.delete_where(type_id, filter).map_err(conv)
    }
    #[cfg(feature = "jobs")]
    fn enqueue(&self, job: &str, payload: &[u8]) -> Result<()> {
        jobs::enqueue(job, payload, None).map_err(conv)
    }
    #[cfg(not(feature = "jobs"))]
    fn enqueue(&self, _job: &str, _payload: &[u8]) -> Result<()> {
        Err(Error::new(
            "forbidden",
            "module does not declare the `jobs` capability",
        ))
    }
    fn log(&self, level: u8, msg: &str) {
        log::emit(level, msg, &[]);
    }
}

/// Runs one handler against the host transaction. The host commits on `Ok`.
pub fn run(
    inv: &wit::Invocation,
    tx: &WitTx,
    f: impl FnOnce(&Ctx<'_>) -> Result<Vec<u8>>,
) -> core::result::Result<Vec<u8>, wit::Error> {
    let host = Host { tx };
    let ctx = Ctx::new(&host, inv.user_id.clone(), inv.locale.clone());
    f(&ctx).map_err(|e| wit::Error {
        code: e.code,
        message: e.message,
        details: None,
    })
}
