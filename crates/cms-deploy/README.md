# cms-deploy

The concrete `ReleaseLoader` (`SiteLoader`): compiles a release's
`modules/<id>/` with `cms-host` (through the HMAC'd `.cwasm` cache) and loads
its `theme/` with `cms-theme`. The deployer pipeline itself lives in
`cms_core::releases`; this crate exists because core can't depend on Wasmtime
or the theme engine. Its tests run whole releases end to end.
