//! Proc macros for `cms-sdk`.
//!
//! `#[cms::command("events.rsvp@1")]`, `#[cms::query("events.upcoming@1")]`,
//! `#[cms::on("user.deleted@1")]` and `#[cms::job("events.send-confirmation")]`
//! keep the function as written and add a hidden byte-level shim next to it.
//! `cms::export! { commands: [rsvp], events: [on_user_deleted], jobs: [...] }`
//! builds the component's `handlers` export from those shims (wasm only).

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Ident, ItemFn, LitStr, Token, bracketed, parse_macro_input};

/// The handler name followed by optional `key = "value"` pairs
/// (`permission = "authenticated"` for commands and queries).
struct HandlerArgs {
    name: LitStr,
    permission: Option<LitStr>,
}

/// What kind of name a handler takes: a versioned contract or a plain job name.
#[derive(Clone, Copy, PartialEq)]
enum NameKind {
    Contract,
    Job,
}

fn parse_args(input: ParseStream, kind: NameKind) -> syn::Result<HandlerArgs> {
    let name: LitStr = input.parse()?;
    let mut permission = None;
    while input.peek(Token![,]) {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        let value: LitStr = input.parse()?;
        match key.to_string().as_str() {
            "permission" if kind == NameKind::Contract => permission = Some(value),
            other => {
                return Err(syn::Error::new(
                    key.span(),
                    format!("unknown argument `{other}`"),
                ));
            }
        }
    }
    let n = name.value();
    let ok = match kind {
        NameKind::Contract => n
            .rsplit_once('@')
            .is_some_and(|(base, major)| !base.is_empty() && major.parse::<u32>().is_ok()),
        NameKind::Job => {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
        }
    };
    if !ok {
        let hint = match kind {
            NameKind::Contract => "contract names look like `module.thing@1`",
            NameKind::Job => "job names look like `module.do-something` (lowercase, `.`, `-`, `_`)",
        };
        return Err(syn::Error::new(name.span(), hint));
    }
    Ok(HandlerArgs { name, permission })
}

struct ContractArgs(HandlerArgs);
impl Parse for ContractArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        parse_args(input, NameKind::Contract).map(Self)
    }
}

struct JobArgs(HandlerArgs);
impl Parse for JobArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        parse_args(input, NameKind::Job).map(Self)
    }
}

fn check_signature(f: &ItemFn, what: &str) -> syn::Result<()> {
    if f.sig.inputs.len() != 2 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            format!("a {what} handler takes exactly two arguments: `(input: T, ctx: &Ctx)`"),
        ));
    }
    if f.sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            f.sig.asyncness,
            "handlers are synchronous; the host does async I/O",
        ));
    }
    if !f.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &f.sig.generics,
            "handlers can't be generic",
        ));
    }
    Ok(())
}

/// Shim + metadata for a handler that returns an output value.
fn valued(f: ItemFn, args: HandlerArgs, prefix: &str, what: &str) -> TokenStream {
    if let Err(e) = check_signature(&f, what) {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_{}_{}", prefix, ident);
    let meta = format_ident!("__CMS_{}_{}", prefix.to_uppercase(), ident);
    let name = &args.name;
    let permission = args
        .permission
        .unwrap_or_else(|| LitStr::new("authenticated", Span::call_site()));
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, input: &[u8]) -> ::cms_sdk::Result<::std::vec::Vec<u8>> {
            let input = ::cms_sdk::__private::decode_input(input)?;
            let output = #ident(input, ctx)?;
            ::core::result::Result::Ok(::cms_sdk::__private::encode(&output))
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: (&str, &str) = (#name, #permission);
    }
    .into()
}

/// Shim + metadata for a handler that returns `Result<()>` (events and jobs).
fn unit(f: ItemFn, args: HandlerArgs, prefix: &str, what: &str) -> TokenStream {
    if let Err(e) = check_signature(&f, what) {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_{}_{}", prefix, ident);
    let meta = format_ident!("__CMS_{}_{}", prefix.to_uppercase(), ident);
    let name = &args.name;
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, input: &[u8]) -> ::cms_sdk::Result<::std::vec::Vec<u8>> {
            let input = ::cms_sdk::__private::decode_input(input)?;
            #ident(input, ctx)?;
            ::core::result::Result::Ok(::std::vec::Vec::new())
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: &str = #name;
    }
    .into()
}

/// An interceptor: `#[cms::interceptor("content.before-save@1")]` on
/// `fn(BeforeSave<T>, &Ctx) -> Result<Intercept<BeforeSave<T>>>`. Runs inside
/// the write's transaction; subscribe to it in module.toml with the types it
/// intercepts.
#[proc_macro_attribute]
pub fn interceptor(args: TokenStream, item: TokenStream) -> TokenStream {
    let ContractArgs(args) = parse_macro_input!(args as ContractArgs);
    if let Some(p) = &args.permission {
        return syn::Error::new(
            p.span(),
            "interceptors take no permission; they run for every matching write",
        )
        .to_compile_error()
        .into();
    }
    let f = parse_macro_input!(item as ItemFn);
    if let Err(e) = check_signature(&f, "interceptor") {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_interceptor_{}", ident);
    let meta = format_ident!("__CMS_INTERCEPTOR_{}", ident);
    let name = &args.name;
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, input: &[u8]) -> ::cms_sdk::Result<::cms_sdk::Intercept<::std::vec::Vec<u8>>> {
            let input = ::cms_sdk::__private::decode_input(input)?;
            let output = #ident(input, ctx)?;
            ::cms_sdk::__private::encode_intercept(output)
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: &str = #name;
    }
    .into()
}

/// A filter: `#[cms::filter("navigation.items.transform@1")]` on
/// `fn(T, &Ctx) -> Result<T>`, a pure transform with the same input and output
/// type. It gets a read-only snapshot (no writes, email or jobs) and 10 ms;
/// subscribe to it in module.toml under `[[subscribes.filters]]`.
#[proc_macro_attribute]
pub fn filter(args: TokenStream, item: TokenStream) -> TokenStream {
    let ContractArgs(args) = parse_macro_input!(args as ContractArgs);
    if let Some(p) = &args.permission {
        return syn::Error::new(
            p.span(),
            "filters take no permission; they run for every matching call",
        )
        .to_compile_error()
        .into();
    }
    let f = parse_macro_input!(item as ItemFn);
    if let Err(e) = check_signature(&f, "filter") {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_filter_{}", ident);
    let meta = format_ident!("__CMS_FILTER_{}", ident);
    let name = &args.name;
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, input: &[u8]) -> ::cms_sdk::Result<::std::vec::Vec<u8>> {
            let input = ::cms_sdk::__private::decode_input(input)?;
            let output = #ident(input, ctx)?;
            ::cms_sdk::__private::encode_payload(&output)
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: &str = #name;
    }
    .into()
}

/// A lifecycle phase: `#[cms::lifecycle("start")]` on
/// `fn(from: Option<String>, ctx: &Ctx) -> Result<()>`. Phases: `install`
/// (first activation), `migrate` (`from` is the old version), `start` and
/// `stop` (each release swap, read-only), `uninstall` (the module is removed).
#[proc_macro_attribute]
pub fn lifecycle(args: TokenStream, item: TokenStream) -> TokenStream {
    let phase = parse_macro_input!(args as LitStr);
    let value = phase.value();
    if !matches!(
        value.as_str(),
        "install" | "migrate" | "start" | "stop" | "uninstall"
    ) {
        return syn::Error::new(
            phase.span(),
            "the phase is one of install, migrate, start, stop or uninstall",
        )
        .to_compile_error()
        .into();
    }
    let f = parse_macro_input!(item as ItemFn);
    if let Err(e) = check_signature(&f, "lifecycle") {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_lifecycle_{}", ident);
    let meta = format_ident!("__CMS_LIFECYCLE_{}", ident);
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, from: ::core::option::Option<::std::string::String>) -> ::cms_sdk::Result<::std::vec::Vec<u8>> {
            #ident(from, ctx)?;
            ::core::result::Result::Ok(::std::vec::Vec::new())
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: &str = #phase;
    }
    .into()
}

/// A named, permissioned write: `#[cms::command("events.rsvp@1", permission = "authenticated")]`.
/// The host runs it in one transaction, committed on `Ok`.
#[proc_macro_attribute]
pub fn command(args: TokenStream, item: TokenStream) -> TokenStream {
    let ContractArgs(args) = parse_macro_input!(args as ContractArgs);
    valued(
        parse_macro_input!(item as ItemFn),
        args,
        "command",
        "command",
    )
}

/// A named read on a read-only snapshot: `#[cms::query("events.upcoming@1", permission = "public")]`.
#[proc_macro_attribute]
pub fn query(args: TokenStream, item: TokenStream) -> TokenStream {
    let ContractArgs(args) = parse_macro_input!(args as ContractArgs);
    valued(parse_macro_input!(item as ItemFn), args, "query", "query")
}

/// An event handler: `#[cms::on("user.deleted@1")]`. Delivered after commit, at least once.
#[proc_macro_attribute]
pub fn on(args: TokenStream, item: TokenStream) -> TokenStream {
    let ContractArgs(args) = parse_macro_input!(args as ContractArgs);
    unit(parse_macro_input!(item as ItemFn), args, "event", "event")
}

/// A background job handler: `#[cms::job("events.send-confirmation")]`.
#[proc_macro_attribute]
pub fn job(args: TokenStream, item: TokenStream) -> TokenStream {
    let JobArgs(args) = parse_macro_input!(args as JobArgs);
    unit(parse_macro_input!(item as ItemFn), args, "job", "job")
}

#[derive(Default)]
struct ExportArgs {
    commands: Vec<Ident>,
    queries: Vec<Ident>,
    events: Vec<Ident>,
    jobs: Vec<Ident>,
    interceptors: Vec<Ident>,
    filters: Vec<Ident>,
    lifecycle: Vec<Ident>,
}

impl Parse for ExportArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = ExportArgs::default();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![:]>()?;
            let content;
            bracketed!(content in input);
            let list: Punctuated<Ident, Token![,]> =
                content.parse_terminated(Ident::parse, Token![,])?;
            match key.to_string().as_str() {
                "commands" => out.commands.extend(list),
                "queries" => out.queries.extend(list),
                "events" => out.events.extend(list),
                "jobs" => out.jobs.extend(list),
                "interceptors" => out.interceptors.extend(list),
                "filters" => out.filters.extend(list),
                "lifecycle" => out.lifecycle.extend(list),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown section `{other}`; expected `commands`, `queries`, `events`, `jobs`, `interceptors`, `filters` or `lifecycle`"
                        ),
                    ));
                }
            }
            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(out)
    }
}

fn idents(list: &[Ident], pattern: &str) -> Vec<Ident> {
    list.iter()
        .map(|i| format_ident!("{}", pattern.replace("{}", &i.to_string())))
        .collect()
}

/// Exports the module's handlers to the host. Call once, at the crate root.
#[proc_macro]
pub fn export(input: TokenStream) -> TokenStream {
    let args = parse_macro_input!(input as ExportArgs);
    let cmd_shims = idents(&args.commands, "__cms_command_{}");
    let cmd_meta = idents(&args.commands, "__CMS_COMMAND_{}");
    let q_shims = idents(&args.queries, "__cms_query_{}");
    let q_meta = idents(&args.queries, "__CMS_QUERY_{}");
    let ev_shims = idents(&args.events, "__cms_event_{}");
    let ev_meta = idents(&args.events, "__CMS_EVENT_{}");
    let job_shims = idents(&args.jobs, "__cms_job_{}");
    let job_meta = idents(&args.jobs, "__CMS_JOB_{}");
    let int_shims = idents(&args.interceptors, "__cms_interceptor_{}");
    let int_meta = idents(&args.interceptors, "__CMS_INTERCEPTOR_{}");
    let f_shims = idents(&args.filters, "__cms_filter_{}");
    let f_meta = idents(&args.filters, "__CMS_FILTER_{}");
    let lc_shims = idents(&args.lifecycle, "__cms_lifecycle_{}");
    let lc_meta = idents(&args.lifecycle, "__CMS_LIFECYCLE_{}");
    quote! {
        #[cfg(target_arch = "wasm32")]
        #[doc(hidden)]
        mod __cms_export {
            #[allow(unused_imports)]
            use super::*;
            use ::cms_sdk::bindings::cms::host::objects::Tx;
            use ::cms_sdk::bindings::cms::host::types::{Error, Invocation};
            use ::cms_sdk::bindings::exports::cms::guest::handlers::{Guest, InterceptorOutcome, LifecyclePhase};

            fn not_found(kind: &str, name: &str) -> Error {
                Error { code: "not_found".into(), message: ::std::format!("no {kind} handler named `{name}`"), details: None }
            }

            pub struct Module;

            impl Guest for Module {
                fn describe() -> ::std::vec::Vec<u8> {
                    let commands: &[(&str, &str)] = &[#(super::#cmd_meta),*];
                    let queries: &[(&str, &str)] = &[#(super::#q_meta),*];
                    let events: &[&str] = &[#(super::#ev_meta),*];
                    let jobs: &[&str] = &[#(super::#job_meta),*];
                    let interceptors: &[&str] = &[#(super::#int_meta),*];
                    let filters: &[&str] = &[#(super::#f_meta),*];
                    let lifecycle: &[&str] = &[#(super::#lc_meta),*];
                    ::cms_sdk::__private::encode(&(commands, queries, events, jobs, interceptors, filters, lifecycle))
                }

                fn on_event(inv: Invocation, name: ::std::string::String, _event_id: ::std::string::String,
                            event: ::std::vec::Vec<u8>, tx: &Tx) -> ::core::result::Result<(), Error> {
                    #(
                        if name == super::#ev_meta {
                            return ::cms_sdk::__private::wasm_run(&inv, tx, |ctx| super::#ev_shims(ctx, &event)).map(|_| ());
                        }
                    )*
                    Err(not_found("event", &name))
                }

                fn run_interceptor(inv: Invocation, name: ::std::string::String, input: ::std::vec::Vec<u8>, tx: &Tx) -> InterceptorOutcome {
                    #(
                        if name == super::#int_meta {
                            return ::cms_sdk::__private::wasm_run_interceptor(&inv, tx, |ctx| super::#int_shims(ctx, &input));
                        }
                    )*
                    // Subscribed in module.toml but not exported: stop the write
                    // rather than silently skip a check.
                    InterceptorOutcome::Veto(Error { code: "internal".into(), message: ::std::format!("no interceptor handler named `{name}`"), details: None })
                }

                fn run_filter(inv: Invocation, name: ::std::string::String, input: ::std::vec::Vec<u8>) -> ::core::result::Result<::std::vec::Vec<u8>, Error> {
                    #(
                        if name == super::#f_meta {
                            return ::cms_sdk::__private::wasm_run_read_only(&inv, |ctx| super::#f_shims(ctx, &input));
                        }
                    )*
                    Err(not_found("filter", &name))
                }

                fn run_command(inv: Invocation, name: ::std::string::String, input: ::std::vec::Vec<u8>, tx: &Tx)
                    -> ::core::result::Result<::std::vec::Vec<u8>, Error> {
                    #(
                        if name == super::#cmd_meta.0 {
                            return ::cms_sdk::__private::wasm_run(&inv, tx, |ctx| super::#cmd_shims(ctx, &input));
                        }
                    )*
                    Err(not_found("command", &name))
                }

                fn run_query(inv: Invocation, name: ::std::string::String, input: ::std::vec::Vec<u8>)
                    -> ::core::result::Result<::std::vec::Vec<u8>, Error> {
                    #(
                        if name == super::#q_meta.0 {
                            return ::cms_sdk::__private::wasm_run_read_only(&inv, |ctx| super::#q_shims(ctx, &input));
                        }
                    )*
                    Err(not_found("query", &name))
                }

                fn run_job(inv: Invocation, name: ::std::string::String, _job_id: ::std::string::String, _attempt: u32,
                           job: ::std::vec::Vec<u8>, tx: &Tx) -> ::core::result::Result<(), Error> {
                    #(
                        if name == super::#job_meta {
                            return ::cms_sdk::__private::wasm_run(&inv, tx, |ctx| super::#job_shims(ctx, &job)).map(|_| ());
                        }
                    )*
                    Err(not_found("job", &name))
                }

                fn lifecycle(inv: Invocation, phase: LifecyclePhase, from: ::core::option::Option<::std::string::String>, tx: &Tx)
                    -> ::core::result::Result<(), Error> {
                    let name = match phase {
                        LifecyclePhase::Install => "install",
                        LifecyclePhase::Migrate => "migrate",
                        LifecyclePhase::Start => "start",
                        LifecyclePhase::Stop => "stop",
                        LifecyclePhase::Uninstall => "uninstall",
                    };
                    #(
                        if name == super::#lc_meta {
                            return ::cms_sdk::__private::wasm_run(&inv, tx, |ctx| super::#lc_shims(ctx, from.clone())).map(|_| ());
                        }
                    )*
                    // A phase the module doesn't handle has nothing to do.
                    let _ = (inv, from, tx);
                    Ok(())
                }
            }

            ::cms_sdk::bindings::__export_module_world!(Module with_types_in ::cms_sdk::bindings);
        }
    }
    .into()
}
