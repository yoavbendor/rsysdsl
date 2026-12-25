//! Zero-alloc compile-time contracts for product lines: modules -> product core + product
//! features -> products. Implemented by `#[sysml::module]`, `#[sysml::product_core]`,
//! `#[sysml::feature]` and `#[sysml::product]`; checked by `rustc`.

use crate::traits::{const_str_eq, Specializes, SysmlPartCore};

/// A library module (`#[sysml::module]`, or a variant of one). Every part of a product core
/// and of a product feature is typed by a module.
pub trait PlModule: SysmlPartCore {}

/// A product core (`#[sysml::product_core]`).
pub trait PlCore: SysmlPartCore {}

/// A product feature or a variant of one (`#[sysml::feature(...)]`).
pub trait PlFeature: SysmlPartCore {
    /// The product core this product feature specializes.
    type Core: PlCore;
    /// The path of this type in Rust: another package can have a feature of the same name.
    const PATH: &'static str;
    /// Its path, then the paths of the features it is a variant of: a product with
    /// `FeatAVariantX` also has `FeatA`.
    const PATHS: &'static [&'static str];
    /// Product features a product with this one must also have.
    const REQUIRES: &'static [&'static str];
    /// Product features a product with this one must not have.
    const EXCLUDES: &'static [&'static str];
}

/// A product (`#[sysml::product(core = C, ...)]`).
pub trait PlProduct: SysmlPartCore {
    type Core: PlCore;
}

/// `rustc` error unless `T` is a `#[sysml::module]` (or a module variant).
pub const fn assert_pl_module<T: PlModule + ?Sized>() {}

/// `rustc` error unless `C` is a `#[sysml::product_core]`.
pub const fn assert_pl_core<C: PlCore + ?Sized>() {}

/// `rustc` error unless `F` is a product feature of the product core `C`.
pub const fn assert_pl_feature_of<F: PlFeature<Core = C> + ?Sized, C: PlCore>() {}

/// The module a part usage is typed by: the field's type, or the element type of a multiplicity
/// usage (`pub solar: [SolarModule; 6]`), so `adapt(solar = SolarModuleV2)` works on both.
pub trait PlUsage {
    type Module: ?Sized;
}

impl<T: PlModule> PlUsage for T {
    type Module = T;
}

impl<T: PlModule, const N: usize> PlUsage for [T; N] {
    type Module = T;
}

/// `rustc` error unless the module variant `V` specializes the module of the usage that `_get`
/// reaches on `H` (the product core or a product feature); a multiplicity usage counts as its
/// element type.
pub fn assert_pl_adapt<H, U: PlUsage + ?Sized, V: Specializes<U::Module> + PlModule>(
    _get: fn(&H) -> &U,
) {
}

/// A reference to an inherited element, for type-checking `core.x.y` / `feat_a.x` paths in
/// `connect`. Only ever named inside closures that are type-checked and never called.
pub fn pl_inherited<T: 'static>() -> &'static T {
    unreachable!()
}

const fn contains(list: &[&str], name: &str) -> bool {
    let mut i = 0;
    while i < list.len() {
        if const_str_eq(list[i], name) {
            return true;
        }
        i += 1;
    }
    false
}

const fn selected(selection: &[&[&str]], name: &str) -> bool {
    let mut i = 0;
    while i < selection.len() {
        if contains(selection[i], name) {
            return true;
        }
        i += 1;
    }
    false
}

/// `true` when every path in `wanted` is in one of the selected product features' `PATHS`.
pub const fn pl_all_selected(selection: &[&[&str]], wanted: &[&str]) -> bool {
    let mut i = 0;
    while i < wanted.len() {
        if !selected(selection, wanted[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// `true` when no path in `unwanted` is in one of the selected product features' `PATHS`.
pub const fn pl_none_selected(selection: &[&[&str]], unwanted: &[&str]) -> bool {
    let mut i = 0;
    while i < unwanted.len() {
        if selected(selection, unwanted[i]) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_checks() {
        let sel: &[&[&str]] = &[&["FeatAVariantX", "FeatA"], &["FeatB"]];
        assert!(pl_all_selected(sel, &["FeatA", "FeatB"]));
        assert!(!pl_all_selected(sel, &["FeatC"]));
        assert!(pl_none_selected(sel, &["FeatC"]));
        assert!(!pl_none_selected(sel, &["FeatA"]));
    }
}
