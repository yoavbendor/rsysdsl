//! From the name of a definition to its place in the generated Rust.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::{last, segments};
use sysml_ir::scope::Scoped;
use sysml_ir::{Package, PackageMember};

use crate::codegen::{to_pascal_ident, to_snake_ident};

/// The definitions that share their name with another. The model refers to them by full path
/// ([`Scoped::with_paths`]), to every other as its author wrote.
#[derive(Default, Clone)]
pub(crate) struct Types {
    /// Full SysML path -> Rust path; `None` inside a part, which is no Rust module.
    shared: BTreeMap<String, Option<String>>,
}

impl Types {
    pub fn new(scoped: &Scoped, packages: &[Package]) -> Self {
        let mut modules = BTreeSet::new();
        package_paths(packages, "", &mut modules);
        let rust = |path: &str| {
            let mut names = segments(path);
            let ident = to_pascal_ident(names.pop()?);
            modules.get(&names.join("::"))?;
            let module: Vec<_> = names.into_iter().map(to_snake_ident).collect();
            Some(format!("crate::{}::{ident}", module.join("::")))
        };
        let shared = scoped.shared().map(|p| (p.to_string(), rust(p)));
        Self {
            shared: shared.collect(),
        }
    }

    /// What tables know the definition by that the model calls `name`: its full path if it
    /// shares its name, else the name alone.
    pub fn key<'n>(&self, name: &'n str) -> &'n str {
        let path = name.trim_start_matches('~');
        match self.shared.contains_key(path) {
            true => path,
            false => last(name),
        }
    }

    /// [`Self::key`] for the definition `name` of a package.
    pub fn own_key(&self, package: &str, name: &str) -> String {
        self.key(&join(package, name)).to_string()
    }

    /// The type in Rust.
    pub fn rust(&self, name: &str) -> String {
        let key = self.key(name);
        let path = self.shared.get(key).cloned().flatten();
        path.unwrap_or_else(|| to_pascal_ident(last(key)))
    }
}

pub(crate) fn join(scope: &str, name: &str) -> String {
    let name = name.trim().trim_matches('\'');
    match scope {
        "" => name.to_string(),
        _ => format!("{scope}::{name}"),
    }
}

fn package_paths(packages: &[Package], scope: &str, out: &mut BTreeSet<String>) {
    for p in packages {
        let path = join(scope, &p.name);
        for m in &p.members {
            if let PackageMember::Package(sub) = m {
                package_paths(std::slice::from_ref(sub), &path, out);
            }
        }
        out.insert(path);
    }
}
