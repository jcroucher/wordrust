//! Calling into a guest, whatever WIT major it was built against (E09-13).
//!
//! A module's `contract` (`cms@1`, …) picks its major. Each major has its own
//! generated bindings ([`crate::bindings`]); this module turns them into one
//! version-neutral surface for the rest of the host: [`Pre`] (a pre-linked
//! component), [`linker`], [`call`] and [`intercept`]. Adding a major means a
//! bindings module, an `impl_world!` line and an arm in each `match`.

use wasmtime::component::{Component, Linker};
use wasmtime::{Engine, Store};

use crate::grants::Grants;
use crate::state::HostState;

/// The WIT majors this host runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Major {
    V1,
    #[cfg(feature = "wit-v2-preview")]
    V2,
}

impl Major {
    /// From a manifest's `contract` (`cms@1`).
    pub fn of(contract: &str) -> Option<Self> {
        match contract {
            "cms@1" => Some(Self::V1),
            #[cfg(feature = "wit-v2-preview")]
            "cms@2" => Some(Self::V2),
            _ => None,
        }
    }

    pub fn contract(self) -> &'static str {
        match self {
            Self::V1 => "cms@1",
            #[cfg(feature = "wit-v2-preview")]
            Self::V2 => "cms@2",
        }
    }
}

/// The invocation context passed to every guest call.
pub struct Inv {
    pub trace_id: String,
    pub request_id: String,
    pub release_id: String,
    /// `Some(id)` for a user principal, `None` for the system.
    pub user_id: Option<String>,
    pub locale: String,
    pub now_ms: u64,
}

/// One entry point of the `handlers` interface (interceptors: [`intercept`]).
/// Payloads are `&Vec<u8>`: the generated bindings take WIT `list<u8>` so.
pub enum Call<'a> {
    Command {
        name: &'a str,
        input: &'a Vec<u8>,
    },
    Query {
        name: &'a str,
        input: &'a Vec<u8>,
    },
    Event {
        name: &'a str,
        id: &'a str,
        input: &'a Vec<u8>,
    },
    Filter {
        name: &'a str,
        input: &'a Vec<u8>,
    },
    Job {
        name: &'a str,
        id: &'a str,
        attempt: u32,
        input: &'a Vec<u8>,
    },
    /// `phase` is one of [`PHASES`].
    Lifecycle {
        phase: &'a str,
        from: Option<&'a str>,
    },
}

/// Lifecycle phases every major has.
pub const PHASES: [&str; 5] = ["install", "migrate", "start", "stop", "uninstall"];

/// A guest's typed error.
#[derive(Debug, Clone)]
pub struct GuestError {
    pub code: String,
    pub message: String,
}

pub type GuestResult = Result<Vec<u8>, GuestError>;

/// What an interceptor decided.
pub enum Intercepted {
    Proceed,
    Enrich(Vec<u8>),
    Veto(GuestError),
}

/// A component pre-linked against its major's world.
pub enum Pre {
    V1(crate::bindings::v1::ModulePre<HostState>),
    #[cfg(feature = "wit-v2-preview")]
    V2(crate::bindings::v2::ModulePre<HostState>),
}

macro_rules! impl_world {
    ($m:ident) => {
        pub(crate) mod $m {
            use wasmtime::component::{HasSelf, Linker, Resource};
            use wasmtime::{Engine, Store};

            use super::{Call, GuestError, GuestResult, Intercepted, Inv};
            use crate::bindings::$m as b;
            use crate::grants::Grants;
            use crate::state::{HostState, TxRes};
            use b::cms::host::types::{Invocation, PrincipalKind};
            use b::exports::cms::guest::handlers::{InterceptorOutcome, LifecyclePhase};

            /// A linker with exactly the interfaces `grants` allow (E09-03).
            pub fn linker(engine: &Engine, grants: &Grants) -> wasmtime::Result<Linker<HostState>> {
                let mut l = Linker::<HostState>::new(engine);
                crate::module::add_wasi(&mut l)?;
                type D = HasSelf<HostState>;
                b::cms::host::types::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                b::cms::host::objects::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                b::cms::host::settings::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                b::cms::host::log::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                b::cms::host::context::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                if grants.email {
                    b::cms::host::email::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                }
                if grants.jobs {
                    b::cms::host::jobs::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                }
                if !grants.http_hosts.is_empty() {
                    b::cms::host::http_egress::add_to_linker::<HostState, D>(&mut l, |s| s)?;
                }
                Ok(l)
            }

            fn inv(i: &Inv) -> Invocation {
                Invocation {
                    trace_id: i.trace_id.clone(),
                    request_id: i.request_id.clone(),
                    release_id: i.release_id.clone(),
                    principal: if i.user_id.is_some() {
                        PrincipalKind::User
                    } else {
                        PrincipalKind::System
                    },
                    user_id: i.user_id.clone(),
                    locale: i.locale.clone(),
                    now_ms: i.now_ms,
                }
            }

            fn phase(p: &str) -> Option<LifecyclePhase> {
                Some(match p {
                    "install" => LifecyclePhase::Install,
                    "migrate" => LifecyclePhase::Migrate,
                    "start" => LifecyclePhase::Start,
                    "stop" => LifecyclePhase::Stop,
                    "uninstall" => LifecyclePhase::Uninstall,
                    _ => return None,
                })
            }

            fn err(e: b::cms::host::types::Error) -> GuestError {
                GuestError {
                    code: e.code,
                    message: e.message,
                }
            }

            pub async fn call(
                pre: &b::ModulePre<HostState>,
                store: &mut Store<HostState>,
                i: &Inv,
                call: Call<'_>,
                tx: u32,
            ) -> wasmtime::Result<GuestResult> {
                let wit = inv(i);
                let instance = pre.instantiate_async(&mut *store).await?;
                let h = instance.cms_guest_handlers();
                let borrow = || Resource::<TxRes>::new_borrow(tx);
                let unit = |r: Result<(), b::cms::host::types::Error>| r.map(|()| Vec::new());
                let r = match call {
                    Call::Command { name, input } => {
                        h.call_run_command(&mut *store, &wit, name, input, borrow())
                            .await?
                    }
                    Call::Query { name, input } => {
                        h.call_run_query(&mut *store, &wit, name, input).await?
                    }
                    Call::Event { name, id, input } => unit(
                        h.call_on_event(&mut *store, &wit, name, id, input, borrow())
                            .await?,
                    ),
                    Call::Filter { name, input } => {
                        h.call_run_filter(&mut *store, &wit, name, input).await?
                    }
                    Call::Job {
                        name,
                        id,
                        attempt,
                        input,
                    } => unit(
                        h.call_run_job(&mut *store, &wit, name, id, attempt, input, borrow())
                            .await?,
                    ),
                    Call::Lifecycle { phase: p, from } => {
                        let p = phase(p)
                            .ok_or_else(|| wasmtime::format_err!("unknown lifecycle phase {p}"))?;
                        unit(
                            h.call_lifecycle(&mut *store, &wit, p, from, borrow())
                                .await?,
                        )
                    }
                };
                Ok(r.map_err(err))
            }

            #[allow(clippy::ptr_arg)]
            pub async fn intercept(
                pre: &b::ModulePre<HostState>,
                store: &mut Store<HostState>,
                i: &Inv,
                name: &str,
                input: &Vec<u8>,
                tx: u32,
            ) -> wasmtime::Result<Intercepted> {
                let wit = inv(i);
                let instance = pre.instantiate_async(&mut *store).await?;
                let out = instance
                    .cms_guest_handlers()
                    .call_run_interceptor(
                        &mut *store,
                        &wit,
                        name,
                        input,
                        Resource::<TxRes>::new_borrow(tx),
                    )
                    .await?;
                Ok(match out {
                    InterceptorOutcome::Proceed => Intercepted::Proceed,
                    InterceptorOutcome::Enrich(bytes) => Intercepted::Enrich(bytes),
                    InterceptorOutcome::Veto(e) => Intercepted::Veto(err(e)),
                })
            }
        }
    };
}

impl_world!(v1);
#[cfg(feature = "wit-v2-preview")]
impl_world!(v2);

/// A linker for `major` with exactly the interfaces `grants` allow.
pub fn linker(
    engine: &Engine,
    major: Major,
    grants: &Grants,
) -> wasmtime::Result<Linker<HostState>> {
    match major {
        Major::V1 => v1::linker(engine, grants),
        #[cfg(feature = "wit-v2-preview")]
        Major::V2 => v2::linker(engine, grants),
    }
}

impl Pre {
    /// Pre-links `component` for `major`. Fails when the component was built
    /// against another major (its imports and exports don't match).
    pub fn new(
        engine: &Engine,
        major: Major,
        grants: &Grants,
        component: &Component,
    ) -> wasmtime::Result<Self> {
        let pre = linker(engine, major, grants)?.instantiate_pre(component)?;
        Ok(match major {
            Major::V1 => Self::V1(crate::bindings::v1::ModulePre::new(pre)?),
            #[cfg(feature = "wit-v2-preview")]
            Major::V2 => Self::V2(crate::bindings::v2::ModulePre::new(pre)?),
        })
    }

    pub fn major(&self) -> Major {
        match self {
            Self::V1(_) => Major::V1,
            #[cfg(feature = "wit-v2-preview")]
            Self::V2(_) => Major::V2,
        }
    }
}

pub async fn call(
    pre: &Pre,
    store: &mut Store<HostState>,
    inv: &Inv,
    c: Call<'_>,
    tx: u32,
) -> wasmtime::Result<GuestResult> {
    match pre {
        Pre::V1(p) => v1::call(p, store, inv, c, tx).await,
        #[cfg(feature = "wit-v2-preview")]
        Pre::V2(p) => v2::call(p, store, inv, c, tx).await,
    }
}

#[allow(clippy::ptr_arg)]
pub async fn intercept(
    pre: &Pre,
    store: &mut Store<HostState>,
    inv: &Inv,
    name: &str,
    input: &Vec<u8>,
    tx: u32,
) -> wasmtime::Result<Intercepted> {
    match pre {
        Pre::V1(p) => v1::intercept(p, store, inv, name, input, tx).await,
        #[cfg(feature = "wit-v2-preview")]
        Pre::V2(p) => v2::intercept(p, store, inv, name, input, tx).await,
    }
}
