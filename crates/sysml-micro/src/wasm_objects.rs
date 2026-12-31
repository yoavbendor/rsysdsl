//! The things that a simulation has values for: one of each part, item and requirement, and one for
//! each of several parts of one kind.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::expr::Expr;
use sysml_ir::names::last;
use sysml_ir::{AttributeUsage, BudgetRole, Formula, PartDef, PartUsage};

use crate::check_exprs::number;
use crate::check_types::{usage_name, SymIndex};

/// How the value of an attribute begins.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Start<'a> {
    Number(f64),
    /// Computed from other values, or from numbers only.
    Formula(&'a Formula),
    /// A text or a value of an enumeration, which no formula computes with.
    Text,
    Missing,
}

/// One value in the memory of the program.
#[derive(Debug, Clone)]
pub(crate) struct Slot<'a> {
    /// `Heater::power`, or `Yard::left::power` for one of several.
    pub key: String,
    pub unit: &'a str,
    pub start: Start<'a>,
    /// The object whose names the formula uses.
    pub owner: usize,
    pub role: Option<BudgetRole>,
    pub is_aggregate: bool,
    /// A value of the library that the model does not set: of no interest to who looks at it.
    pub is_hidden: bool,
}

impl Slot<'_> {
    pub fn offset(slot: usize) -> u32 {
        slot as u32 * 8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Part,
    Item,
    Requirement,
}

#[derive(Debug, Clone)]
pub(crate) struct Object<'a> {
    pub def: &'a str,
    pub kind: Kind,
    /// One of several parts of one kind.
    pub is_instance: bool,
    pub values: BTreeMap<&'a str, usize>,
}

pub(crate) struct Objects<'m, 'a> {
    idx: &'m SymIndex<'a>,
    pub slots: Vec<Slot<'a>>,
    pub all: Vec<Object<'a>>,
    by_def: BTreeMap<&'a str, usize>,
    /// By the definition that declares the part, and the name of the part.
    instances: BTreeMap<(&'a str, &'a str), usize>,
    user_defs: BTreeSet<&'a str>,
}

impl<'m, 'a> Objects<'m, 'a> {
    pub fn new(idx: &'m SymIndex<'a>) -> Self {
        let mut out = Self {
            idx,
            slots: Vec::new(),
            all: Vec::new(),
            by_def: BTreeMap::new(),
            instances: BTreeMap::new(),
            user_defs: idx
                .user_parts
                .iter()
                .map(|(_, p)| p.name.as_str())
                .collect(),
        };
        for (_, part) in &idx.user_parts {
            out.add_part(part, &mut BTreeSet::new());
        }
        for (_, item) in &idx.user_items {
            let mut attrs: Vec<_> = item.attributes.iter().collect();
            let bases = item
                .specializes
                .iter()
                .filter_map(|b| idx.items.get(last(b)));
            attrs.extend(bases.flat_map(|b| &b.attributes));
            out.add_def(&item.name, Kind::Item, &attrs);
        }
        for (_, req) in &idx.user_reqs {
            let attrs: Vec<_> = req.attributes.iter().collect();
            out.add_def(&req.name, Kind::Requirement, &attrs);
        }
        for (_, part) in &idx.user_parts {
            out.add_instances(part);
        }
        out
    }

    pub fn of_def(&self, name: &str) -> Option<usize> {
        self.by_def.get(last(name)).copied()
    }

    /// All parts that are a `name`, also as something more special.
    pub fn that_are(&self, name: &str) -> Vec<usize> {
        let is_it = |o: &usize| {
            let object = &self.all[*o];
            object.kind == Kind::Part && self.idx.specializes_or_eq(object.def, name)
        };
        (0..self.all.len()).filter(is_it).collect()
    }

    /// The parts that the system has: whatever is in no other part, and all in it. A definition of
    /// which each part has values of its own is none of them, nor is one that only others
    /// specialize, nor another kind of a part that the system does not have.
    pub fn in_use(&self) -> BTreeSet<usize> {
        let user_parts = || self.idx.user_parts.iter().map(|(_, part)| *part);
        let owned = |part: &&'a PartDef| part.parts.iter().filter(|p| !p.is_ref);
        let kinds = user_parts().flat_map(|part| owned(&part));
        let kinds: BTreeSet<&str> = kinds
            .filter_map(|p| p.type_names.first().map(|t| last(t)))
            .collect();
        let is_a = |a: &str, b: &str| self.idx.specializes_or_eq(a, b);
        let is_kind_of_part = |part: &PartDef| {
            let related = |kind: &&str| is_a(kind, &part.name) || is_a(&part.name, kind);
            part.is_abstract || kinds.iter().any(related)
        };
        let roots = user_parts().filter(|part| !is_kind_of_part(part));
        let mut open: Vec<usize> = roots.filter_map(|part| self.of_def(&part.name)).collect();
        let mut out = BTreeSet::new();
        while let Some(object) = open.pop() {
            if out.insert(object) {
                let lineage = self.idx.lineage(self.all[object].def).into_iter();
                let names = lineage.flat_map(|d| owned(&d)).filter_map(usage_name);
                open.extend(names.filter_map(|name| self.child(object, name)));
            }
        }
        out
    }

    /// The parts in use that are a `name` and have values of their own. Two that share all that a
    /// `name` has are one and the same for its states.
    pub fn apart(&self, name: &str) -> Vec<usize> {
        let in_use = self.in_use();
        let mut out: Vec<usize> = Vec::new();
        let base = self.of_def(name);
        let names: Vec<&str> =
            base.map_or(Vec::new(), |b| self.all[b].values.keys().copied().collect());
        let shared = |a: usize, b: usize| {
            let same = |n: &&str| self.all[a].values.get(n) == self.all[b].values.get(n);
            names.iter().all(same)
        };
        for object in self.that_are(name) {
            if in_use.contains(&object) && !out.iter().any(|o| shared(*o, object)) {
                out.push(object);
            }
        }
        out
    }

    /// Readable label for `object` (`Parent::child` for instances, otherwise the part def name).
    pub fn label(&self, object: usize) -> String {
        let obj = &self.all[object];
        if obj.is_instance {
            if let Some(&slot) = obj.values.values().next() {
                let key = &self.slots[slot].key;
                let tail = last(key);
                if let Some(prefix) = key.strip_suffix(tail).and_then(|s| s.strip_suffix("::")) {
                    return prefix.to_string();
                }
            }
        }
        obj.def.to_string()
    }

    /// The value `path` (`motor.power`) of `object`.
    pub fn slot<S: AsRef<str>>(&self, object: usize, path: &[S]) -> Option<usize> {
        let (value, parts) = path.split_last()?;
        let mut object = object;
        for part in parts {
            object = self.child(object, part.as_ref())?;
        }
        self.all[object].values.get(value.as_ref()).copied()
    }

    pub fn child(&self, object: usize, name: &str) -> Option<usize> {
        for def in self.idx.lineage(self.all[object].def) {
            let Some(part) = def.parts.iter().find(|p| usage_name(p) == Some(name)) else {
                continue;
            };
            let instance = self.instances.get(&(def.name.as_str(), name)).copied();
            return instance.or_else(|| self.of_def(part.type_names.first()?));
        }
        None
    }

    fn add_def(&mut self, def: &'a str, kind: Kind, attrs: &[&'a AttributeUsage]) {
        let id = self.push(def, kind, false);
        self.by_def.insert(def, id);
        self.add_values(id, def, attrs);
    }

    fn push(&mut self, def: &'a str, kind: Kind, is_instance: bool) -> usize {
        self.all.push(Object {
            def,
            kind,
            is_instance,
            values: BTreeMap::new(),
        });
        self.all.len() - 1
    }

    /// A part that changes nothing it inherits has the values of what it specializes. With any
    /// change it has values of its own, as the others can depend on the changed one.
    fn add_part(&mut self, part: &'a PartDef, open: &mut BTreeSet<&'a str>) {
        if self.by_def.contains_key(part.name.as_str()) || !open.insert(&part.name) {
            return;
        }
        let lineage = self.idx.lineage(&part.name);
        let bases = &lineage[1..];
        let is_user = |d: &&PartDef| self.user_defs.contains(d.name.as_str());
        let of_user: Vec<_> = bases.iter().copied().filter(is_user).collect();
        for base in &of_user {
            self.add_part(base, open);
        }
        let shares = !changes_inherited(part, bases);
        let own = lineage.iter().filter(|d| !shares || !of_user.contains(d));
        let attrs: Vec<_> = own.flat_map(|d| &d.attributes).collect();
        self.add_def(&part.name, Kind::Part, &attrs);
        if shares {
            let id = self.by_def[part.name.as_str()];
            let bases = of_user.iter().filter_map(|b| self.of_def(&b.name));
            let inherited: Vec<_> = bases.flat_map(|b| self.all[b].values.clone()).collect();
            for (name, slot) in inherited {
                self.all[id].values.entry(name).or_insert(slot);
            }
        }
    }

    /// The parts of `part` that are not the only one of their kind there, or have values of their own.
    fn add_instances(&mut self, part: &'a PartDef) {
        let lineage = self.idx.lineage(&part.name);
        let siblings: Vec<&PartUsage> = lineage.iter().flat_map(|d| &d.parts).collect();
        let kind = |p: &'a PartUsage| p.type_names.first().map(|t| last(t));
        for child in part.parts.iter().filter(|c| !c.is_ref) {
            let (Some(name), Some(def)) = (usage_name(child), kind(child)) else {
                continue;
            };
            let same = siblings
                .iter()
                .filter(|s| s.type_names.first().map(|t| last(t)) == Some(def));
            let is_only = same.count() < 2 && child.attributes.is_empty();
            if is_only || self.idx.part(def).is_none() {
                continue;
            }
            let id = self.push(def, Kind::Part, true);
            self.instances.insert((&part.name, name), id);
            let mut attrs: Vec<_> = child.attributes.iter().collect();
            attrs.extend(
                self.idx
                    .lineage(def)
                    .into_iter()
                    .flat_map(|d| &d.attributes),
            );
            self.add_values(id, &format!("{}::{name}", part.name), &attrs);
        }
    }

    /// Each value of a part that is the only one of its kind where it is, as `Unit::motor::power`.
    pub fn only_ones(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for (_, part) in &self.idx.user_parts {
            for child in part.parts.iter().filter(|c| !c.is_ref) {
                let Some(name) = usage_name(child) else {
                    continue;
                };
                let known = self.instances.contains_key(&(part.name.as_str(), name));
                let def = child.type_names.first().and_then(|t| self.of_def(t));
                let Some(object) = def.filter(|_| !known) else {
                    continue;
                };
                for (value, slot) in &self.all[object].values {
                    out.push((format!("{}::{name}::{value}", part.name), *slot));
                }
            }
        }
        out
    }

    /// One value for each name in `attrs`, which have the nearest declaration first.
    fn add_values(&mut self, object: usize, owner: &str, attrs: &[&'a AttributeUsage]) {
        for name in attrs.iter().filter_map(|a| a.known_as()) {
            if self.all[object].values.contains_key(name) {
                continue;
            }
            let same = || attrs.iter().filter(|a| a.known_as() == Some(name));
            let value = same().find_map(|a| a.value.as_ref());
            self.slots.push(Slot {
                key: format!("{owner}::{name}"),
                unit: same().find_map(|a| a.unit.as_deref()).unwrap_or_default(),
                start: start(value),
                owner: object,
                role: same().find_map(|a| a.budget_role),
                is_aggregate: same().any(|a| a.budget_aggregate),
                is_hidden: value.is_none() && !self.is_of_user(object, name),
            });
            self.all[object].values.insert(name, self.slots.len() - 1);
        }
    }

    fn is_of_user(&self, object: usize, name: &str) -> bool {
        let object = &self.all[object];
        let declares = |d: &&PartDef| {
            let mut names = d.attributes.iter().map(|a| a.known_as());
            self.user_defs.contains(d.name.as_str()) && names.any(|n| n == Some(name))
        };
        object.kind != Kind::Part || self.idx.lineage(object.def).iter().any(declares)
    }

    /// The values of `role` that make up the total of `object`, and how many there are of each.
    pub fn total(&self, object: usize, role: BudgetRole) -> Result<Vec<(usize, f64)>, String> {
        if !matches!(
            role,
            BudgetRole::Mass | BudgetRole::Power | BudgetRole::Cost | BudgetRole::WasteHeat
        ) {
            return Err(format!("`budget({role:?})` is not the sum of the parts"));
        }
        let mut open = BTreeSet::new();
        let out = self.total_below(object, role, &mut open)?;
        match out.is_empty() {
            true => Err(format!(
                "no part has a value with the role {role:?}: mark them, `@role({name})` or in Rust `budget = \"{name}\"`",
                name = role.as_str()
            )),
            false => Ok(out),
        }
    }

    fn total_below(
        &self,
        object: usize,
        role: BudgetRole,
        open: &mut BTreeSet<usize>,
    ) -> Result<Vec<(usize, f64)>, String> {
        if !open.insert(object) {
            return Ok(Vec::new());
        }
        let def = self.all[object].def;
        let slots = self.all[object].values.values();
        let own = slots.filter(|s| {
            let slot = &self.slots[**s];
            slot.role == Some(role) && !matches!(slot.start, Start::Missing)
        });
        let mut out: Vec<_> = own.map(|s| (*s, 1.0)).collect();
        if out.iter().any(|(s, _)| self.slots[*s].is_aggregate) {
            open.remove(&object);
            return Ok(out);
        }
        let mut below = Vec::new();
        for part in self.idx.owned_parts(def) {
            let child = usage_name(part).and_then(|name| self.child(object, name));
            let Some(child) = child else { continue };
            let inner = self.total_below(child, role, open)?;
            if inner.is_empty() {
                continue;
            }
            let count = count(part).ok_or_else(|| {
                let name = usage_name(part).unwrap_or_default();
                format!("nobody knows how many `{name}` a `{def}` has")
            })?;
            below.extend(inner.into_iter().map(|(slot, n)| (slot, n * count)));
        }
        if !out.is_empty() && !below.is_empty() {
            return Err(format!(
                "`{def}` has a value with the role {role:?}, and so have its parts: mark it `aggregate` if it is their total"
            ));
        }
        open.remove(&object);
        out.extend(below);
        Ok(out)
    }
}

/// Whether `part` declares anew what one of `bases` has.
fn changes_inherited(part: &PartDef, bases: &[&PartDef]) -> bool {
    let has_value = |name| {
        bases
            .iter()
            .any(|b| b.attributes.iter().any(|a| a.known_as() == name))
    };
    let has_part = |name| {
        bases
            .iter()
            .any(|b| b.parts.iter().any(|p| usage_name(p) == name))
    };
    part.attributes.iter().any(|a| has_value(a.known_as()))
        || part.parts.iter().any(|p| has_part(usage_name(p)))
}

fn start(value: Option<&Formula>) -> Start<'_> {
    let Some(formula) = value else {
        return Start::Missing;
    };
    match (number(formula), formula.tree()) {
        (Some(n), _) => Start::Number(n),
        (_, Ok(Expr::Bool(b))) => Start::Number(f64::from(u8::from(*b))),
        (_, Ok(Expr::Str(_)) | Err(_)) => Start::Text,
        _ => Start::Formula(formula),
    }
}

fn count(part: &PartUsage) -> Option<f64> {
    let Some(m) = &part.multiplicity else {
        return Some(1.0);
    };
    let is_fixed = m.lower.as_ref().is_none_or(|l| *l == m.upper);
    m.upper.trim().parse().ok().filter(|_| is_fixed)
}
