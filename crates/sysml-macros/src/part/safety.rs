//! ISO 26262 attributes of a part: failure modes and ASIL decomposition.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, Path};

use crate::util::KvArgs;

/// `#[sysml::fmea(failure_mode = "...", effect = "...", severity = 1..=10, ...)]`.
pub fn fmea(attr: &Attribute) -> syn::Result<TokenStream> {
    let args: KvArgs = attr.parse_args()?;
    let text = |key: &str| {
        let missing = format!("missing `{key} = \"...\"` in #[sysml::fmea(...)]");
        args.get_str(key)
            .ok_or_else(|| syn::Error::new_spanned(attr, missing))
    };
    let failure_mode = text("failure_mode")?;
    let effect = text("effect")?;
    let severity = rating(attr, &args, "severity")?;
    let occurrence = rating(attr, &args, "occurrence")?;
    let detection = rating(attr, &args, "detection")?;
    let asil = if let Some(label) = args.get_str("asil") {
        quote!(::std::option::Option::Some(::std::string::String::from(#label)))
    } else if let Some(level) = args.get_path("asil") {
        quote!(::std::option::Option::Some(::std::string::String::from(
            <#level as ::sysml_dsl::core_contracts::AsilLevel>::LABEL
        )))
    } else {
        quote!(::std::option::Option::None)
    };
    Ok(quote! {
        ::sysml_dsl::ir::FmeaEntry {
            failure_mode: ::std::string::String::from(#failure_mode),
            effect: ::std::string::String::from(#effect),
            severity: #severity,
            occurrence: #occurrence,
            detection: #detection,
            asil: #asil,
        }
    })
}

/// A rating of an FMEA entry: a whole number from 1 to 10.
fn rating(attr: &Attribute, args: &KvArgs, key: &str) -> syn::Result<u8> {
    let error = |what: String| syn::Error::new_spanned(attr, what + " in #[sysml::fmea(...)]");
    let raw = args
        .get_str(key)
        .ok_or_else(|| error(format!("missing `{key} = 1..=10`")))?;
    let value: u8 = raw
        .parse()
        .map_err(|_| error(format!("`{key}` must be an integer 1..=10")))?;
    if !(1..=10).contains(&value) {
        return Err(error(format!("`{key}` must be in 1..=10 (got {value})")));
    }
    Ok(value)
}

/// `#[sysml::asil_decompose(goal = G, left = A, left_asil = AsilB, right = B, right_asil = AsilB)]`:
/// the entry in the model, and the check that the two levels add up to the goal's.
pub fn asil_decomposition(attr: &Attribute) -> syn::Result<(TokenStream, TokenStream)> {
    let args: KvArgs = attr.parse_args()?;
    let path = |key: &str, example: &str| -> syn::Result<Path> {
        let expected = format!("expected `{key} = {example}` in #[sysml::asil_decompose(...)]");
        args.get_path(key)
            .ok_or_else(|| syn::Error::new_spanned(attr, expected))
    };
    let goal = path("goal", "SafetyGoalReq")?;
    let left = path("left", "LeftPart")?;
    let left_asil = path("left_asil", "AsilB")?;
    let right = path("right", "RightPart")?;
    let right_asil = path("right_asil", "AsilB")?;
    let entry = quote! {
        ::sysml_dsl::ir::AsilDecompositionMeta {
            goal: ::std::string::String::from(<#goal as ::sysml_dsl::core_contracts::SysmlRequirementCore>::REQ_ID),
            left_part: ::std::string::String::from(<#left as ::sysml_dsl::core_contracts::SysmlPartCore>::SYSML_NAME),
            left_asil: ::std::string::String::from(<#left_asil as ::sysml_dsl::core_contracts::AsilLevel>::LABEL),
            right_part: ::std::string::String::from(<#right as ::sysml_dsl::core_contracts::SysmlPartCore>::SYSML_NAME),
            right_asil: ::std::string::String::from(<#right_asil as ::sysml_dsl::core_contracts::AsilLevel>::LABEL),
        }
    };
    let check = quote! {
        const _: fn() = || {
            ::sysml_dsl::core_contracts::assert_asil_decomposition::<
                #goal, #left, #left_asil, #right, #right_asil
            >();
        };
    };
    Ok((entry, check))
}
