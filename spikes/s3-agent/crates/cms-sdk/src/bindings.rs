//! wit-bindgen output for `cms:guest/module`. Modules never use this directly.
#![allow(clippy::all, missing_docs)]

wit_bindgen::generate!({
    path: "wit",
    world: "cms:guest/module",
    generate_all,
    pub_export_macro: true,
    export_macro_name: "__export_module_world",
    default_bindings_module: "::cms_sdk::bindings",
});
