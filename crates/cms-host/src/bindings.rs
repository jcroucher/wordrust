//! Host bindings, one module per supported WIT major (E09-02, E09-13),
//! generated from the repository's WIT directories: `wit/` is `cms@1`, and
//! `wit-preview-v2/` a simulated `cms@2` (feature `wit-v2-preview`).
//!
//! The rest of the host is written against version-neutral types: the host
//! functions are compiled once per major (`host_impl`), and calls into a
//! guest go through [`crate::world`].

pub mod v1 {
    wasmtime::component::bindgen!({
        path: "../../wit",
        world: "cms:guest/module",
        imports: { default: async | trappable },
        exports: { default: async },
        with: {
            "cms:host/objects@1.0.0.tx": crate::state::TxRes,
        },
    });
}

#[cfg(feature = "wit-v2-preview")]
pub mod v2 {
    wasmtime::component::bindgen!({
        path: "../../wit-preview-v2",
        world: "cms:guest/module",
        imports: { default: async | trappable },
        exports: { default: async },
        with: {
            "cms:host/objects@2.0.0.tx": crate::state::TxRes,
        },
    });
}
