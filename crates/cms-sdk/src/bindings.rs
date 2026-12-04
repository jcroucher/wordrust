//! wit-bindgen output for `cms:guest/module`. Modules never use this directly.
//! `wit/` is `cms@1`; the `wit-v2-preview` feature builds against the
//! simulated `cms@2` in `wit-preview-v2/` instead (E09-13, tests and CI only).
#![allow(clippy::all, missing_docs)]

#[cfg(not(feature = "wit-v2-preview"))]
wit_bindgen::generate!({
    path: "../../wit",
    world: "cms:guest/module",
    generate_all,
    pub_export_macro: true,
    export_macro_name: "__export_module_world",
    default_bindings_module: "::cms_sdk::bindings",
});

#[cfg(feature = "wit-v2-preview")]
wit_bindgen::generate!({
    path: "../../wit-preview-v2",
    world: "cms:guest/module",
    generate_all,
    pub_export_macro: true,
    export_macro_name: "__export_module_world",
    default_bindings_module: "::cms_sdk::bindings",
});
