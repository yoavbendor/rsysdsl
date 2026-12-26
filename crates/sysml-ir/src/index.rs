//! A model's definitions by name, and the value tree of any of its elements.
//!
//! Each feature is resolved into a [`Feature`] tree: the definition's specialization chain
//! (base first), then the feature's typed definition, then the redefinitions written on the
//! usage. `default` and bound values are treated alike: the most specific one wins.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::names::last_bare;
use crate::values::Feature;
use crate::{
    AttributeUsage, Model, Multiplicity, PackageMember, PartDef, PartUsage, PortUsage,
    RequirementUsage,
};

pub enum DefRef<'a> {
    Part(&'a PartDef),
    Attrs(&'a [AttributeUsage], &'a [String]),
}

/// Definition index over every package (simple names; the last `::` segment).
pub struct Index<'a> {
    pub defs: HashMap<String, DefRef<'a>>,
    pub requirements: HashMap<String, &'a RequirementUsage>,
    /// The definitions of library packages: what they set is a default, not the model's choice.
    library: HashSet<String>,
    pub system_parts: Vec<&'a PartUsage>,
    /// Trees already built, by definition and nesting depth.
    trees: RefCell<HashMap<(String, usize), Rc<Feature>>>,
}

impl<'a> Index<'a> {
    pub fn new(model: &'a Model) -> Self {
        let mut ix = Index {
            defs: HashMap::new(),
            requirements: HashMap::new(),
            library: HashSet::new(),
            system_parts: Vec::new(),
            trees: RefCell::default(),
        };
        for p in &model.packages {
            ix.add_members(&p.members, p.is_library);
        }
        ix
    }

    fn add_members(&mut self, members: &'a [PackageMember], library: bool) {
        for m in members {
            if let (true, Some(name)) = (library, def_name(m)) {
                self.library.insert(name.to_string());
            }
            match m {
                PackageMember::Package(p) => self.add_members(&p.members, library || p.is_library),
                PackageMember::PartDef(d) => {
                    self.defs.insert(d.name.clone(), DefRef::Part(d));
                }
                PackageMember::AttributeDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::PortDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::InterfaceDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::FlowDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::RequirementDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::RequirementUsage(r) => {
                    self.requirements.insert(r.name.clone(), r);
                }
                PackageMember::PartUsage(u) => self.system_parts.push(u),
                _ => {}
            }
        }
    }

    fn specializes(&self, name: &str) -> Vec<String> {
        match self.defs.get(last_bare(name)) {
            Some(DefRef::Part(d)) => d.specializes.clone(),
            Some(DefRef::Attrs(_, s)) => s.to_vec(),
            None => Vec::new(),
        }
    }

    /// True when `ty` is `base` or specializes it (transitively).
    pub fn is_a(&self, ty: &str, base: &str) -> bool {
        let mut stack = vec![last_bare(ty).to_string()];
        let mut seen = 0;
        while let Some(t) = stack.pop() {
            if t == base {
                return true;
            }
            seen += 1;
            if seen > 64 {
                break;
            }
            for s in self.specializes(&t) {
                stack.push(last_bare(&s).to_string());
            }
        }
        false
    }

    /// Value tree of a definition, specializations first.
    pub fn def_tree(&self, name: &str) -> Feature {
        Feature::clone(&self.def_tree_depth(name, 0))
    }

    fn def_tree_depth(&self, name: &str, depth: usize) -> Rc<Feature> {
        let key = (last_bare(name).to_string(), depth);
        if let Some(t) = self.trees.borrow().get(&key) {
            return t.clone();
        }
        let t = Rc::new(self.build_tree(name, depth));
        self.trees.borrow_mut().insert(key, t.clone());
        t
    }

    fn build_tree(&self, name: &str, depth: usize) -> Feature {
        let mut t = Feature::default();
        if depth > 32 {
            return t;
        }
        let Some(d) = self.defs.get(last_bare(name)) else {
            return t;
        };
        match d {
            DefRef::Part(pd) => {
                for s in &pd.specializes {
                    t.overlay(&self.def_tree_depth(s, depth + 1));
                }
                for a in &pd.attributes {
                    self.apply_attr(&mut t, a, depth);
                }
                for pu in &pd.parts {
                    self.apply_part(&mut t, pu, depth);
                }
                for p in &pd.ports {
                    self.apply_port(&mut t, p, depth);
                }
            }
            DefRef::Attrs(attrs, specs) => {
                for s in specs.iter() {
                    t.overlay(&self.def_tree_depth(s, depth + 1));
                }
                for a in attrs.iter() {
                    self.apply_attr(&mut t, a, depth);
                }
            }
        }
        t.ty = Some(last_bare(name).to_string());
        if self.library.contains(last_bare(name)) {
            not_redefined(&mut t);
        }
        t
    }

    fn apply_attr(&self, t: &mut Feature, a: &AttributeUsage, depth: usize) {
        let Some(key) = a
            .name
            .clone()
            .or_else(|| a.redefines.first().map(|r| last_bare(r).to_string()))
        else {
            return;
        };
        let node = t.entry(&key);
        if let Some(ty) = &a.type_name {
            if node.ty.as_deref() != Some(last_bare(ty)) {
                let base = self.def_tree_depth(ty, depth + 1);
                node.overlay(&base);
                node.ty = Some(last_bare(ty).to_string());
            }
        }
        if let Some(sub) = a.subsets.first() {
            if let (Some(src), Some(name)) = (t.kids.get(last_bare(sub)).cloned(), &a.name) {
                let node = t.entry(name);
                let mut merged = src;
                merged.is_collection = false;
                merged.overlay(node);
                merged.order = node.order;
                *node = merged;
            }
        }
        let key = a
            .name
            .clone()
            .or_else(|| a.redefines.first().map(|r| last_bare(r).to_string()))
            .unwrap();
        let node = t.kids.get_mut(&key).unwrap();
        if let Some(v) = &a.value {
            let value = Some((v.clone(), a.unit.clone()));
            // Saying what is so already changes nothing.
            node.redefined |= !a.redefines.is_empty() && value != node.value;
            node.value = value;
        }
        node.subsets = a.subsets.iter().map(|s| last_bare(s).to_string()).collect();
        node.optional = is_optional(&a.multiplicity) && a.value.is_none();
        if a.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        for n in &a.nested_attributes {
            self.apply_attr(node, n, depth);
        }
    }

    fn apply_part(&self, t: &mut Feature, pu: &PartUsage, depth: usize) {
        let Some(key) = pu
            .name
            .clone()
            .or_else(|| pu.redefines.first().map(|r| last_bare(r).to_string()))
        else {
            return;
        };
        let mut node = take(t, &key, &pu.redefines);
        if let Some(ty) = pu.type_names.first() {
            let mut base = Feature::clone(&self.def_tree_depth(ty, depth + 1));
            base.overlay(&node);
            base.ty = Some(last_bare(ty).to_string());
            base.order = node.order;
            node = base;
        }
        if let Some(src) = pu.subsets.first().and_then(|s| t.kids.get(last_bare(s))) {
            node = subset(src, node);
        }
        node.subsets = pu
            .subsets
            .iter()
            .map(|s| last_bare(s).to_string())
            .collect();
        node.optional = is_optional(&pu.multiplicity);
        node.is_part = !pu.is_ref || node.is_part;
        if pu.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        if let Some(v) = &pu.default_value {
            node.value = Some((v.clone(), None));
            node.redefined = !pu.redefines.is_empty();
        }
        for a in &pu.attributes {
            self.apply_attr(&mut node, a, depth);
        }
        for p in &pu.nested_parts {
            self.apply_part(&mut node, p, depth);
        }
        for p in &pu.ports {
            self.apply_port(&mut node, p, depth);
        }
        t.kids.insert(key, node);
    }

    fn apply_port(&self, t: &mut Feature, p: &PortUsage, depth: usize) {
        let key = if p.name.is_empty() {
            match p.redefines.first() {
                Some(r) => last_bare(r).to_string(),
                None => return,
            }
        } else {
            p.name.clone()
        };
        let mut node = take(t, &key, &p.redefines);
        if let Some(sub) = p.subsets.first() {
            if let Some(src) = t.kids.get(last_bare(sub)) {
                node = subset(src, node);
            }
        }
        if !p.type_name.is_empty() {
            let mut base = Feature::clone(&self.def_tree_depth(&p.type_name, depth + 1));
            base.overlay(&node);
            base.order = node.order;
            node = base;
        }
        node.subsets = p.subsets.iter().map(|s| last_bare(s).to_string()).collect();
        node.optional = is_optional(&p.multiplicity);
        node.is_port = true;
        if p.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        for a in &p.attributes {
            self.apply_attr(&mut node, a, depth);
        }
        t.kids.insert(key, node);
    }

    /// Value tree of a part usage: its type's, then its own body.
    pub fn part_tree(&self, pu: &PartUsage) -> Feature {
        let mut t = Feature::default();
        self.apply_part(&mut t, pu, 0);
        t.kids.into_values().next().unwrap_or_default()
    }

    /// Value tree of a usage-level feature list (body attributes only, no definition defaults).
    pub fn body_tree(&self, attrs: &[AttributeUsage]) -> Feature {
        let mut t = Feature::default();
        for a in attrs {
            self.apply_attr(&mut t, a, 0);
        }
        t
    }
}

fn def_name(m: &PackageMember) -> Option<&str> {
    Some(match m {
        PackageMember::PartDef(d) => &d.name,
        PackageMember::AttributeDef(d) => &d.name,
        PackageMember::PortDef(d) => &d.name,
        PackageMember::InterfaceDef(d) => &d.name,
        PackageMember::FlowDef(d) => &d.name,
        PackageMember::RequirementDef(d) => &d.name,
        _ => return None,
    })
}

fn not_redefined(t: &mut Feature) {
    t.redefined = false;
    t.library = true;
    t.kids.values_mut().for_each(not_redefined);
}

fn is_optional(m: &Option<Multiplicity>) -> bool {
    m.as_ref()
        .is_some_and(|m| m.lower.as_deref() == Some("0") && m.upper == "1")
}

/// Removes the feature `key` from `t`, or the one it redefines under a new name.
fn take(t: &mut Feature, key: &str, redefines: &[String]) -> Feature {
    let order = t.next_order();
    let old = redefines
        .first()
        .map(|r| last_bare(r))
        .filter(|r| *r != key);
    match (t.kids.remove(key), old.and_then(|r| t.kids.remove(r))) {
        (Some(own), _) => own,
        (None, Some(mut renamed)) => {
            renamed.renames = renamed.renames.or(old.map(str::to_string));
            renamed
        }
        (None, None) => Feature {
            order,
            ..Feature::default()
        },
    }
}

/// `node`, a member of the collection `src`: what the collection says of its members, then its
/// own.
fn subset(src: &Feature, node: Feature) -> Feature {
    let mut merged = src.clone();
    merged.is_collection = false;
    merged.overlay(&node);
    merged.order = node.order;
    merged
}
