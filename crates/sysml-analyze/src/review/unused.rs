//! `unused_definition`: ports and items that nothing in the model uses.

use super::*;

/// The types that the model uses, by their last name.
#[derive(Default)]
struct Used<'a> {
    types: BTreeSet<&'a str>,
    /// The definitions, each with its package.
    ports: Vec<(&'a str, &'a str)>,
    items: Vec<(&'a str, &'a str)>,
}

pub(super) fn unused_definitions(model: &Model) -> Vec<ReviewFinding> {
    let mut used = Used::default();
    model.packages.iter().for_each(|pkg| used.package(pkg));
    let ports = used.ports.iter().map(|(package, name)| {
        let issue =
            format!("Port definition `{name}` is never referenced by any part or interface.");
        let fix =
            format!("Use `{name}` on a part (`#[sysml::port]`) or remove the unused definition.");
        (*package, *name, issue, fix)
    });
    let items = used.items.iter().map(|(package, name)| {
        let issue = format!(
            "Item definition `{name}` is never referenced by any port, action, or state."
        );
        let fix = format!(
            "Use `{name}` in a port (`#[sysml::out_item]`/`#[sysml::in_item]`) or remove the unused definition."
        );
        (*package, *name, issue, fix)
    });
    let unused = ports.chain(items).filter(|d| !used.types.contains(d.1));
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

impl<'a> Used<'a> {
    fn names(&mut self, types: impl IntoIterator<Item = &'a String>) {
        let types = types.into_iter().filter(|ty| !ty.is_empty());
        self.types.extend(types.map(|ty| last(ty)));
    }

    fn package(&mut self, pkg: &'a Package) {
        if pkg.is_library {
            return;
        }
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => self.package(sub),
                PackageMember::ActionDef(a) => {
                    self.names(&a.specializes);
                    self.names(a.params.iter().filter_map(|p| p.type_name.as_ref()));
                    self.steps(&a.body);
                }
                PackageMember::PortDef(p) => {
                    self.ports
                        .extend((!p.is_abstract).then_some((&*pkg.name, &*p.name)));
                    self.names(&p.specializes);
                    self.names(p.items.iter().map(|i| &i.type_name));
                }
                PackageMember::ItemDef(i) => {
                    self.items
                        .extend((!i.is_abstract).then_some((&*pkg.name, &*i.name)));
                    self.names(&i.specializes);
                }
                PackageMember::InterfaceDef(i) => self.names(i.ends.iter().map(|e| &e.type_name)),
                PackageMember::PartDef(p) => self.part_def(p),
                PackageMember::PartUsage(u) => self.part(u),
                PackageMember::StateDef(s) => {
                    self.actions([&s.entry_action, &s.do_action, &s.exit_action]);
                    self.names(s.transitions.iter().filter_map(|t| t.trigger.as_ref()));
                    s.states.iter().for_each(|s| self.state(s));
                }
                _ => {}
            }
        }
    }

    fn part_def(&mut self, p: &'a PartDef) {
        self.names(p.performs.iter().filter_map(|a| a.action_type.as_ref()));
        self.names(p.ports.iter().map(|port| &port.type_name));
        self.names(p.items.iter().map(|i| &i.type_name));
        self.names(p.flows.iter().filter_map(|f| f.item_type.as_ref()));
        p.exhibit_states.iter().for_each(|s| self.state(s));
        p.parts.iter().for_each(|u| self.part(u));
    }

    fn part(&mut self, u: &'a PartUsage) {
        self.names(u.performs.iter().filter_map(|a| a.action_type.as_ref()));
        self.names(u.ports.iter().map(|port| &port.type_name));
        self.names(u.items.iter().map(|i| &i.type_name));
        self.names(u.flows.iter().filter_map(|f| f.item_type.as_ref()));
        u.nested_parts.iter().for_each(|u| self.part(u));
        u.portions.iter().for_each(|p| self.portion(p));
    }

    fn portion(&mut self, p: &'a PortionUsage) {
        self.names(p.performs.iter().filter_map(|a| a.action_type.as_ref()));
        p.parts.iter().for_each(|u| self.part(u));
        p.portions.iter().for_each(|p| self.portion(p));
    }

    fn state(&mut self, s: &'a StateUsage) {
        self.actions([&s.entry_action, &s.do_action, &s.exit_action]);
        self.names(s.transitions.iter().filter_map(|t| t.trigger.as_ref()));
        s.states.iter().for_each(|s| self.state(s));
    }

    fn actions(&mut self, actions: [&'a Option<ActionUsage>; 3]) {
        for a in actions.into_iter().flatten() {
            self.names(&a.type_name);
            self.steps(&a.body);
        }
    }

    fn steps(&mut self, body: &'a [sysml_ir::BodyStep]) {
        let actions = sysml_ir::performed(body).into_iter();
        self.names(actions.filter_map(|a| a.type_name.as_ref()));
    }
}
