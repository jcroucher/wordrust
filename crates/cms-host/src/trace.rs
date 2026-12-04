//! Per-invocation tracing (E08-11, extension-api §9): every call into a
//! module runs inside a `cms.invoke` span (INFO) with
//!
//! - `module.id`, `module.version`, `contract` (the command, query, event,
//!   job, filter, interceptor or lifecycle phase), `primitive` (its kind),
//!   `release.id`, `request.id`, set when it starts;
//! - `duration_us`, `outcome` (`ok`, `err:<code>`, `veto:<code>`, `trap`,
//!   `deadline`), `attempts` (serialization re-runs included) and
//!   `mem_peak_bytes` (the largest linear memory granted), set when it ends.
//!
//! Everything logged during the call, the guest's own `log` lines included,
//! is inside the span, so the admin's log view attributes it to the module
//! ([`cms_core::diagnostics`]). A completed span is also logged as one
//! `invocation` event (DEBUG), for log pipelines that drop spans.

use std::time::Instant;

use cms_core::error::ApiResult;
use cms_core::extension::{Interception, Invocation, InvocationKind, Outcome};
use tracing::Span;
use tracing::field::Empty;

use crate::module::LoadedModule;

/// How a trap from the epoch deadline is described ([`crate::invoke`]).
pub(crate) const DEADLINE_MESSAGE: &str = "the module ran past its time limit";

pub(crate) fn primitive(kind: InvocationKind) -> &'static str {
    match kind {
        InvocationKind::Command => "command",
        InvocationKind::Query => "query",
        InvocationKind::Event => "event",
        InvocationKind::Job => "job",
        InvocationKind::Interceptor => "interceptor",
        InvocationKind::Filter => "filter",
        InvocationKind::Lifecycle => "lifecycle",
    }
}

pub(crate) fn span(module: &LoadedModule, inv: &Invocation, release_id: &str) -> Span {
    tracing::info_span!(
        "cms.invoke",
        module.id = %module.manifest.id,
        module.version = %module.manifest.version,
        contract = %inv.name,
        primitive = primitive(inv.kind),
        release.id = %release_id,
        request.id = %inv.request_id,
        duration_us = Empty,
        outcome = Empty,
        attempts = Empty,
        mem_peak_bytes = Empty,
    )
}

/// Records how a call ended on its span.
pub(crate) fn finish(span: &Span, started: Instant, outcome: &str) {
    let us = started.elapsed().as_micros() as u64;
    span.record("duration_us", us);
    span.record("outcome", outcome);
    span.in_scope(|| tracing::debug!(duration_us = us, outcome, "invocation"));
}

pub(crate) fn outcome(r: &ApiResult<Outcome>) -> String {
    match r {
        Ok(Outcome::Ok(_)) => "ok".into(),
        Ok(Outcome::GuestError { code, .. }) => format!("err:{code}"),
        Ok(Outcome::Trap { message }) if message.starts_with(DEADLINE_MESSAGE) => "deadline".into(),
        Ok(Outcome::Trap { .. }) => "trap".into(),
        Err(e) => format!("err:{}", e.code),
    }
}

pub(crate) fn interception(r: &ApiResult<Interception>) -> String {
    match r {
        Ok(Interception::Proceed | Interception::Enrich(_)) => "ok".into(),
        Ok(Interception::Veto { code, .. }) => format!("veto:{code}"),
        Err(e) if e.code == "interceptor_timeout" => "deadline".into(),
        Err(e) if e.code == "interceptor_failed" => "trap".into(),
        Err(e) => format!("err:{}", e.code),
    }
}

/// The span's memory high-water mark, from inside the call.
pub(crate) fn record_memory(peak: usize) {
    Span::current().record("mem_peak_bytes", peak as u64);
}
