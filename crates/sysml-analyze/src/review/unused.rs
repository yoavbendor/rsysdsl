//! `unused_definition`: ports and items that nothing in the model uses.

use super::*;
use sysml_ir::names::last_bare;

/// The definitions that could be used, each with its package.
#[derive(Default)]
struct Defined<'a> {
    ports: Vec<(&'a str, &'a str)>,
    items: Vec<(&'a str, &'a str)>,
}

pub(super) fn unused_definitions(model: &Model) -> Vec<ReviewFinding> {
    let own = || model.packages.iter().filter(|p| !p.is_library);
    let used: BTreeSet<String> = own().flat_map(|p| p.names_used()).collect();
    let mut defined = Defined::default();
    own().for_each(|p| defined.package(p));
    let ports = defined.ports.iter().map(|(package, name)| {
        let issue =
            format!("Port definition `{name}` is never referenced by any part or interface.");
        let fix =
            format!("Use `{name}` on a part (`#[sysml::port]`) or remove the unused definition.");
        (*package, *name, issue, fix)
    });
    let items = defined.items.iter().map(|(package, name)| {
        let issue = format!(
            "Item definition `{name}` is never referenced by any port, action, or state."
        );
        let fix = format!(
            "Use `{name}` in a port (`#[sysml::out_item]`/`#[sysml::in_item]`) or remove the unused definition."
        );
        (*package, *name, issue, fix)
    });
    let unused = ports
        .chain(items)
        .filter(|d| !used.contains(last_bare(d.1)));
    unused
        .map(|(package, name, issue, fix)| ReviewFinding {
            id: String::new(),
            severity: Severity::Info,
            code: "unused_definition".to_string(),
            category: "hierarchy".to_string(),
            package: package.to_string(),
            element: format!("{package}::{name}"),
            issue,
            fix,
        })
        .collect()
}

impl<'a> Defined<'a> {
    fn package(&mut self, pkg: &'a Package) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) if !sub.is_library => self.package(sub),
                PackageMember::PortDef(p) if !p.is_abstract => {
                    self.ports.push((&pkg.name, &p.name))
                }
                PackageMember::ItemDef(i) if !i.is_abstract => {
                    self.items.push((&pkg.name, &i.name))
                }
                _ => {}
            }
        }
    }
}
