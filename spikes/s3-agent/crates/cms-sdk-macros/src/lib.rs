//! Proc macros for `cms-sdk` (S3 prototype).
//!
//! `#[cms::command("events.rsvp@1")]` and `#[cms::on("user.deleted@1")]` keep the
//! function as written and add a hidden byte-level shim next to it.
//! `cms::export! { commands: [rsvp], events: [on_user_deleted] }` builds the
//! component's `handlers` export from those shims (wasm only).

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Ident, ItemFn, LitStr, Token, bracketed, parse_macro_input};

/// `"name@major"` followed by optional `key = "value"` pairs (e.g. `permission = "authenticated"`).
struct HandlerArgs {
    name: LitStr,
    permission: Option<LitStr>,
}

impl Parse for HandlerArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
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
                "permission" => permission = Some(value),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown argument `{other}`; expected `permission`"),
                    ));
                }
            }
        }
        let n = name.value();
        let ok = n
            .rsplit_once('@')
            .is_some_and(|(base, major)| !base.is_empty() && major.parse::<u32>().is_ok());
        if !ok {
            return Err(syn::Error::new(
                name.span(),
                "contract names look like `module.thing@1`",
            ));
        }
        Ok(Self { name, permission })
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
    Ok(())
}

#[proc_macro_attribute]
pub fn command(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as HandlerArgs);
    let f = parse_macro_input!(item as ItemFn);
    if let Err(e) = check_signature(&f, "command") {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_command_{}", ident);
    let meta = format_ident!("__CMS_COMMAND_{}", ident);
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

#[proc_macro_attribute]
pub fn on(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as HandlerArgs);
    let f = parse_macro_input!(item as ItemFn);
    if let Err(e) = check_signature(&f, "event") {
        return e.to_compile_error().into();
    }
    let ident = &f.sig.ident;
    let shim = format_ident!("__cms_event_{}", ident);
    let meta = format_ident!("__CMS_EVENT_{}", ident);
    let name = &args.name;
    quote! {
        #f

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub fn #shim(ctx: &::cms_sdk::Ctx<'_>, event: &[u8]) -> ::cms_sdk::Result<::std::vec::Vec<u8>> {
            let event = ::cms_sdk::__private::decode_input(event)?;
            #ident(event, ctx)?;
            ::core::result::Result::Ok(::std::vec::Vec::new())
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals, dead_code)]
        pub const #meta: &str = #name;
    }
    .into()
}

struct ExportArgs {
    commands: Vec<Ident>,
    events: Vec<Ident>,
}

impl Parse for ExportArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = ExportArgs {
            commands: Vec::new(),
            events: Vec::new(),
        };
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![:]>()?;
            let content;
            bracketed!(content in input);
            let list: Punctuated<Ident, Token![,]> =
                content.parse_terminated(Ident::parse, Token![,])?;
            match key.to_string().as_str() {
                "commands" => out.commands.extend(list),
                "events" => out.events.extend(list),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown section `{other}`; expected `commands` or `events`"),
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

/// Exports the module's handlers to the host. Call once, at the crate root.
#[proc_macro]
pub fn export(input: TokenStream) -> TokenStream {
    let args = parse_macro_input!(input as ExportArgs);
    let cmd_shims: Vec<_> = args
        .commands
        .iter()
        .map(|i| format_ident!("__cms_command_{}", i))
        .collect();
    let cmd_meta: Vec<_> = args
        .commands
        .iter()
        .map(|i| format_ident!("__CMS_COMMAND_{}", i))
        .collect();
    let ev_shims: Vec<_> = args
        .events
        .iter()
        .map(|i| format_ident!("__cms_event_{}", i))
        .collect();
    let ev_meta: Vec<_> = args
        .events
        .iter()
        .map(|i| format_ident!("__CMS_EVENT_{}", i))
        .collect();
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
                    let events: &[&str] = &[#(super::#ev_meta),*];
                    ::cms_sdk::__private::encode(&(commands, events))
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

                fn run_interceptor(_: Invocation, _: ::std::string::String, _: ::std::vec::Vec<u8>, _: &Tx) -> InterceptorOutcome {
                    InterceptorOutcome::Proceed
                }

                fn run_filter(_: Invocation, name: ::std::string::String, _: ::std::vec::Vec<u8>) -> ::core::result::Result<::std::vec::Vec<u8>, Error> {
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

                fn run_query(_: Invocation, name: ::std::string::String, _: ::std::vec::Vec<u8>) -> ::core::result::Result<::std::vec::Vec<u8>, Error> {
                    Err(not_found("query", &name))
                }

                fn run_job(_: Invocation, name: ::std::string::String, _: ::std::string::String, _: u32,
                           _: ::std::vec::Vec<u8>, _: &Tx) -> ::core::result::Result<(), Error> {
                    Err(not_found("job", &name))
                }

                fn lifecycle(_: Invocation, _: LifecyclePhase, _: ::core::option::Option<::std::string::String>, _: &Tx)
                    -> ::core::result::Result<(), Error> {
                    Ok(())
                }
            }

            ::cms_sdk::bindings::__export_module_world!(Module with_types_in ::cms_sdk::bindings);
        }
    }
    .into()
}
