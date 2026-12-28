//! From a Rust type to the name a model has for it.
//!
//! In a package that has a `Motor`, the field `pub m: crate::right::Motor` means `Right::Motor`.
//! The macros see only the text of the type, which `use` and `type` can change; `rustc` knows the
//! type itself. So `#[sysml::package]` gives each definition its full path ([`Defined`]), and a
//! reference asks its type for it ([`TypeName`]).
//!
//! References stay short where that is clear. While a package is built ([`build`]), a name that
//! the package has itself, or uses for something else already, makes the reference a full path.
//! What the short ones mean is noted in [`Package::meanings`]; [`settle`] looks at it when all
//! packages are together, and writes the path where SysML would not find it by the short one.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::marker::PhantomData;

use crate::names::{last, owner_and_name};
use crate::{Package, PackageMember};

/// A definition of a model.
pub trait Defined {
    /// Its full path in the model: `Right::Motor`.
    const PATH: &'static str;
}

/// `TypeName::<T>::OF.name("Motor")`: how the package that is being built refers to `T`, which
/// Rust calls `Motor`. A type that is no definition ([`Undefined`]) keeps that name.
pub struct TypeName<T: ?Sized>(PhantomData<T>);

impl<T: ?Sized> TypeName<T> {
    pub const OF: Self = Self(PhantomData);
}

impl<T: Defined + ?Sized> TypeName<T> {
    pub const PATH: Option<&'static str> = Some(T::PATH);

    pub fn name(&self, _rust: &str) -> String {
        reference(T::PATH)
    }
}

/// The method of [`TypeName`] for every other type. (Rust takes the one above where it fits.)
pub trait Undefined {
    const PATH: Option<&'static str> = None;

    fn name(&self, rust: &str) -> String {
        rust.to_string()
    }
}

impl<T: ?Sized> Undefined for TypeName<T> {}

/// Whether a type written as text can be the definition `path`: its path, or the end of it.
pub const fn can_mean(written: &str, path: Option<&str>) -> bool {
    const fn unquote(name: &[u8], mut end: usize) -> usize {
        while end > 0 && name[end - 1] == b'\'' {
            end -= 1;
        }
        end
    }
    let Some(path) = path else { return true };
    let (path, written) = (path.as_bytes(), written.as_bytes());
    let (mut p, mut w) = (path.len(), written.len());
    loop {
        (p, w) = (unquote(path, p), unquote(written, w));
        if p == 0 || w == 0 {
            return (p == 0 || path[p - 1] == b':') && (w == 0 || written[w - 1] == b':');
        }
        if path[p - 1] != written[w - 1] {
            return false;
        }
        (p, w) = (p - 1, w - 1);
    }
}

/// `TcamRule` of the path `SysmlNet::TcamRule`.
pub const fn short(path: &'static str) -> &'static str {
    let mut start = path.len();
    while start > 0 && path.as_bytes()[start - 1] != b':' {
        start -= 1;
    }
    path.split_at(start).1
}

/// A package while its members are made.
struct Building {
    path: &'static str,
    /// The names of its own definitions.
    own: &'static [&'static str],
    meanings: BTreeMap<String, String>,
}

thread_local! {
    /// The package being built, after the ones around it.
    static BUILDING: RefCell<Vec<Building>> = const { RefCell::new(Vec::new()) };
}

/// The package `path` with the definitions `own`, from `members`.
pub fn build(
    path: &'static str,
    own: &'static [&'static str],
    package: impl FnOnce() -> Package,
) -> Package {
    /// Also when `package` panics.
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            BUILDING.with_borrow_mut(|b| b.pop());
        }
    }
    let meanings = BTreeMap::new();
    let building = Building {
        path,
        own,
        meanings,
    };
    BUILDING.with_borrow_mut(|b| b.push(building));
    let _leave = Leave;
    let mut package = package();
    package.meanings = BUILDING.with_borrow_mut(|b| {
        let building = b.last_mut().map(|b| std::mem::take(&mut b.meanings));
        building.unwrap_or_default()
    });
    package
}

fn reference(path: &str) -> String {
    let (package, name) = owner_and_name(path).unwrap_or(("", path));
    BUILDING.with_borrow_mut(|b| {
        let Some(here) = b.last_mut().filter(|b| b.path != package) else {
            return name.to_string();
        };
        let known = here.meanings.entry(name.to_string());
        let is_other = here.own.contains(&name) || *known.or_insert(path.to_string()) != path;
        if is_other { path } else { name }.to_string()
    })
}

/// Writes the full path where a short name could mean something else in the whole model.
pub(crate) fn settle(packages: &mut Vec<Package>) {
    if !packages.iter().any(has_meanings) {
        return;
    }
    let mut model = crate::Model {
        packages: std::mem::take(packages),
        ..Default::default()
    };
    let mut meanings = BTreeMap::new();
    take_meanings(&mut model.packages, "", &mut meanings);
    crate::scope::write_paths(&mut model, &meanings);
    *packages = model.packages;
}

fn has_meanings(p: &Package) -> bool {
    let inner = |m: &PackageMember| matches!(m, PackageMember::Package(p) if has_meanings(p));
    !p.meanings.is_empty() || p.members.iter().any(inner)
}

/// The meaning of each short name, by package.
pub(crate) type Meanings = BTreeMap<String, BTreeMap<String, String>>;

fn take_meanings(packages: &mut [Package], scope: &str, all: &mut Meanings) {
    for p in packages {
        let path = crate::scope::join(scope, last(&p.name));
        let own = std::mem::take(&mut p.meanings);
        all.entry(path.clone()).or_default().extend(own);
        for m in &mut p.members {
            if let PackageMember::Package(sub) = m {
                take_meanings(std::slice::from_mut(sub), &path, all);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{can_mean, short};

    #[test]
    fn a_text_means_a_definition_when_its_path_ends_so() {
        let means = |text| can_mean(text, Some("House::'Desk lamp'::Bulb"));
        for text in [
            "Bulb",
            "'Bulb'",
            "'Desk lamp'::Bulb",
            "$::House::'Desk lamp'::Bulb",
        ] {
            assert!(means(text), "{text}");
        }
        for text in ["bulb", "RedBulb", "ulb", "Lamp::Bulb", "House"] {
            assert!(!means(text), "{text}");
        }
        assert!(can_mean("Real", None));
        assert_eq!((short("A::B"), short("B")), ("B", "B"));
    }
}
