//! `check_network!`: the SysmlStdNet configuration checks (`sysml_net::check`), run by rustc.
//!
//! The macro reads a network model while the crate compiles, elaborates it as `net-sim` does,
//! and turns every finding the model does not allow into a compile error. It runs the same code
//! as `rsysdsl net-check`, so the two never disagree.
//!
//! ```
//! // The reference network: addresses derived, VLAN 1, no loop. It compiles.
//! sysml_net_check::check_network!(files = ["../sysml-net/sysml/NetSensorsRef.sysml"]);
//! ```
//!
//! Two sensors with the same MAC in one broadcast domain do not compile:
//!
//! ```compile_fail
//! sysml_net_check::check_network!(
//!     files = ["../sysml-net/sysml/NetSensorsRef.sysml"],
//!     set = [
//!         r#"c1.eth.macAddress="02:00:5e:00:00:01""#,
//!         r#"c2.eth.macAddress="02:00:5e:00:00:01""#,
//!     ],
//! );
//! ```
//!
//! unless one of them allows it, with a reason (a fault-injection variant of the model):
//!
//! ```
//! sysml_net_check::check_network!(
//!     files = ["../sysml-net/sysml/NetSensorsRef.sysml"],
//!     set = [
//!         r#"c1.eth.macAddress="02:00:5e:00:00:01""#,
//!         r#"c2.eth.macAddress="02:00:5e:00:00:01""#,
//!         r#"c2.eth.allow=("mac_clash: duplicate-MAC fault test")"#,
//!     ],
//! );
//! ```
//!
//! A fault variant of the system (`part storm :> baseline8`) is checked as the whole system.
//! A second trunk between the two switches closes a loop no bridge protects:
//!
//! ```compile_fail
//! sysml_net_check::check_network!(
//!     files = ["../sysml-net/sysml/NetSensorsRef.sysml"],
//!     sysml = r#"package Storm { private import NetSensorsRef::*; private import SysmlStdNet::*;
//!         part storm :> baseline8 { interface trunk2 : EthLink connect sw1.p7 to sw2.p7; } }"#,
//!     root = "storm",
//! );
//! ```
//!
//! The burst-alignment bounds are checked too: aligned single-burst frames overflow a 100 kB
//! switch queue (`buffer_overflow_risk`), so this does not compile either:
//!
//! ```compile_fail
//! sysml_net_check::check_network!(
//!     files = ["../sysml-net/sysml/NetSensorsRef.sysml"],
//!     set = ["*.release.pattern=singleBurst", "sw*.egress.queues.capacity=100000 [B]"],
//! );
//! ```
//!
//! Warnings (an overflow only with the bursts aligned the worst way, e.g. while the clocks
//! settle) and the per-queue bounds are reported by `rsysdsl net-check`, not by the macro.
//!
//! Arguments, comma separated:
//! - `files = ["…"]`: model files, relative to the calling crate's `Cargo.toml` directory.
//!   `SysmlStdNet` is added when none of them defines it. Each file is also passed to
//!   `include_bytes!`, so editing it recompiles the crate.
//! - `sysml = r#"…"#`: model text inline, in addition to or instead of `files`.
//! - `root = "…"`: the system part (default: the one holding a `GptpDomain`).
//! - `set = ["path=value", …]`: overrides, as `net-sim --set`.

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, ExprArray, ExprLit, Ident, Lit, LitStr, Token};

struct Arg {
    key: Ident,
    value: Expr,
}

impl Parse for Arg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let key = input.parse()?;
        input.parse::<Token![=]>()?;
        Ok(Arg {
            key,
            value: input.parse()?,
        })
    }
}

struct Args(Punctuated<Arg, Token![,]>);

impl Parse for Args {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(Args(Punctuated::parse_terminated(input)?))
    }
}

fn lit_str(e: &Expr) -> syn::Result<LitStr> {
    match e {
        Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) => Ok(s.clone()),
        _ => Err(syn::Error::new_spanned(e, "expected a string literal")),
    }
}

fn lit_strs(e: &Expr) -> syn::Result<Vec<LitStr>> {
    match e {
        Expr::Array(ExprArray { elems, .. }) => elems.iter().map(lit_str).collect(),
        _ => Err(syn::Error::new_spanned(e, "expected [\"…\", …]")),
    }
}

#[derive(Default)]
struct Request {
    files: Vec<LitStr>,
    inline: Option<LitStr>,
    root: Option<String>,
    set: Vec<LitStr>,
}

fn request(args: Args) -> syn::Result<Request> {
    let mut r = Request::default();
    for a in args.0 {
        match a.key.to_string().as_str() {
            "files" => r.files = lit_strs(&a.value)?,
            "sysml" => r.inline = Some(lit_str(&a.value)?),
            "root" => r.root = Some(lit_str(&a.value)?.value()),
            "set" => r.set = lit_strs(&a.value)?,
            other => {
                return Err(syn::Error::new_spanned(
                    &a.key,
                    format!("unknown argument `{other}` (files, sysml, root, set)"),
                ))
            }
        }
    }
    if r.files.is_empty() && r.inline.is_none() {
        return Err(syn::Error::new(
            Span::call_site(),
            "give the model: files = [\"…\"] or sysml = r#\"…\"#",
        ));
    }
    Ok(r)
}

/// Check a SysmlStdNet network model at compile time; see the crate documentation.
#[proc_macro]
pub fn check_network(input: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(input as Args);
    match request(args).and_then(expand) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand(r: Request) -> syn::Result<proc_macro2::TokenStream> {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let mut units = Vec::new();
    let mut tracked = Vec::new();
    for f in &r.files {
        let path = std::path::Path::new(&dir).join(f.value());
        let text = std::fs::read_to_string(&path).map_err(|e| {
            syn::Error::new(f.span(), format!("cannot read {}: {e}", path.display()))
        })?;
        tracked.push(path.display().to_string());
        units.push((f.value(), text));
    }
    if let Some(t) = &r.inline {
        units.push(("<inline>".to_string(), t.value()));
    }
    if !units.iter().any(|(_, t)| t.contains("package SysmlStdNet")) {
        units.push((
            "<SysmlStdNet>".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ));
    }
    let mut overrides = Vec::new();
    for s in &r.set {
        overrides.push(
            s.value()
                .parse::<sysml_net::elaborate::Override>()
                .map_err(|e| syn::Error::new(s.span(), e))?,
        );
    }
    let opts = sysml_net::elaborate::ElaborateOptions {
        root: r.root,
        overrides,
    };
    let spec = sysml_net::elaborate::elaborate_units(&units, &opts)
        .map_err(|e| syn::Error::new(Span::call_site(), format!("network model: {e}")))?;
    let (findings, _) = sysml_net::check::check_all(&spec);
    let errors: Vec<String> = findings
        .iter()
        .filter(|f| f.is_error())
        .map(|f| {
            format!(
                "error[{}]: {} (allow it on one of {} with `allow = (\"{}: <reason>\")`)",
                f.check,
                f.message,
                f.elements.join(", "),
                f.check
            )
        })
        .collect();
    Ok(quote! {
        const _: () = {
            #( const _: &[u8] = include_bytes!(#tracked); )*
            #( compile_error!(#errors); )*
        };
    })
}
