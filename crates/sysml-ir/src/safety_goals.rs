//! Which state machines a safety goal is about.
//!
//! A goal with a safe state (`@SafetyGoal { safeState = "Off"; }`) does not name a machine. The model
//! says it with `satisfy`: the goal is about the machines of the parts that satisfy it, of the
//! parts these are in, and of the parts that specialize them. When that gives no machine, the goal
//! is about every one.
//!
//! The model has a name of its own for every definition ([`crate::scope::analyze`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::names::{last, path_names};
use crate::{
    Model, Package, PackageMember, PartDef, PartUsage, PortionUsage, RequirementDef,
    RequirementUsage, SatisfyStmt, StateDef, StateUsage,
};

/// A safety goal that names a safe state.
pub struct Goal<'a> {
    pub package: &'a str,
    pub requirement: &'a RequirementDef,
    pub safe_state: &'a str,
    /// The machines it is about: definitions, and states written in a part.
    machines: Vec<Machine<'a>>,
}

#[derive(Clone, Copy)]
enum Machine<'a> {
    Def(&'a StateDef),
    InPart(&'a StateUsage),
}

impl Goal<'_> {
    /// Whether the goal is about this machine and this is the state it calls safe.
    pub fn is_safe(&self, machine: &str, state: &str) -> bool {
        let mut defs = self.machines.iter().filter_map(|m| match m {
            Machine::Def(d) => Some(d.name.as_str()),
            Machine::InPart(_) => None,
        });
        let is_about = self.machines.is_empty() || defs.any(|name| name == machine);
        is_about && is_same(self.safe_state, state)
    }

    /// Whether there are machines it is about and none has the safe state.
    pub fn misses_its_state(&self) -> bool {
        let has = |m: &Machine| has_state(m.states(), self.safe_state);
        !self.machines.is_empty() && !self.machines.iter().any(has)
    }
}

impl<'a> Machine<'a> {
    fn states(self) -> &'a [StateUsage] {
        match self {
            Machine::Def(d) => &d.states,
            Machine::InPart(s) => &s.states,
        }
    }
}

fn has_state(states: &[StateUsage], name: &str) -> bool {
    let has = |s: &StateUsage| is_same(&s.name, name) || has_state(&s.states, name);
    states.iter().any(has)
}

/// `doorOpen`, `DoorOpen` and `door_open` are one state: Rust and SysML write it in their own way.
fn is_same(a: &str, b: &str) -> bool {
    let letters = |s: &str| -> String {
        let kept = s.chars().filter(|c| *c != '_' && !c.is_whitespace());
        kept.map(|c| c.to_ascii_lowercase()).collect()
    };
    letters(a) == letters(b)
}

/// The safety goals of the model that name a safe state.
pub fn goals(model: &Model) -> Vec<Goal<'_>> {
    let mut found = Links::default();
    for package in &model.packages {
        found.package(package);
    }
    let all: Vec<Machine> = found.state_defs.values().map(|d| Machine::Def(d)).collect();
    let goals = found.goals.iter();
    goals
        .map(|(package, requirement, safe_state)| {
            let mut machines = found.machines_of(requirement);
            if machines.iter().all(|m| m.states().is_empty()) {
                machines.clone_from(&all);
            }
            Goal {
                package,
                requirement,
                safe_state,
                machines,
            }
        })
        .collect()
}

/// What the model says about parts, their machines and the requirements they satisfy.
#[derive(Default)]
struct Links<'a> {
    goals: Vec<(&'a str, &'a RequirementDef, &'a str)>,
    state_defs: BTreeMap<&'a str, &'a StateDef>,
    parts: BTreeMap<&'a str, &'a PartDef>,
    /// The parts that have a part inside, or specialize it.
    users: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// The types of a part usage, by its name.
    types: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// Requirement usages: package, name and definition.
    usages: Vec<(&'a str, &'a str, &'a str)>,
    satisfied: Vec<Satisfied<'a>>,
}

struct Satisfied<'a> {
    package: &'a str,
    statement: &'a SatisfyStmt,
    /// The part it is written in, and the types of the usage it is written in.
    parts: BTreeSet<&'a str>,
}

impl<'a> Links<'a> {
    fn package(&mut self, package: &'a Package) {
        if package.comes_with_the_tool() {
            return;
        }
        for member in &package.members {
            match member {
                PackageMember::Package(p) => self.package(p),
                PackageMember::PartDef(p) => self.part(&package.name, p),
                PackageMember::PartUsage(u) => self.part_usage(&package.name, None, u),
                PackageMember::StateDef(s) => {
                    self.state_defs.insert(&s.name, s);
                }
                PackageMember::RequirementDef(r) => self.requirement(&package.name, r),
                PackageMember::RequirementUsage(r) => self.requirement_usage(&package.name, r),
                PackageMember::Satisfy(s) => self.satisfy(&package.name, s, BTreeSet::new()),
                _ => {}
            }
        }
    }

    fn part(&mut self, package: &'a str, part: &'a PartDef) {
        self.parts.insert(&part.name, part);
        for base in &part.specializes {
            self.users.entry(last(base)).or_default().insert(&part.name);
        }
        for s in &part.satisfies {
            self.satisfy(package, s, BTreeSet::from([part.name.as_str()]));
        }
        for r in &part.requirements {
            self.requirement_usage(package, r);
        }
        for u in &part.parts {
            self.part_usage(package, Some(&part.name), u);
        }
    }

    fn part_usage(&mut self, package: &'a str, owner: Option<&'a str>, usage: &'a PartUsage) {
        let types: BTreeSet<&str> = usage.type_names.iter().map(|t| last(t)).collect();
        for ty in &types {
            self.users.entry(ty).or_default().extend(owner);
        }
        if let Some(name) = &usage.name {
            self.types.entry(name).or_default().extend(&types);
        }
        for s in &usage.satisfies {
            let parts = types.iter().copied().chain(owner).collect();
            self.satisfy(package, s, parts);
        }
        for r in &usage.requirements {
            self.requirement_usage(package, r);
        }
        for u in &usage.nested_parts {
            self.part_usage(package, owner, u);
        }
        for p in &usage.portions {
            self.portion(package, owner, p);
        }
    }

    fn portion(&mut self, package: &'a str, owner: Option<&'a str>, portion: &'a PortionUsage) {
        for u in &portion.parts {
            self.part_usage(package, owner, u);
        }
        for p in &portion.portions {
            self.portion(package, owner, p);
        }
    }

    fn requirement(&mut self, package: &'a str, requirement: &'a RequirementDef) {
        let goal = requirement.safety_goal.as_ref();
        let safe_state = goal.map_or("", |g| g.safe_state.trim());
        if !safe_state.is_empty() {
            self.goals.push((package, requirement, safe_state));
        }
        for r in &requirement.nested_requirements {
            self.requirement_usage(package, r);
        }
    }

    fn requirement_usage(&mut self, package: &'a str, usage: &'a RequirementUsage) {
        if let Some(ty) = &usage.type_name {
            self.usages.push((package, &usage.name, last(ty)));
        }
        for s in &usage.satisfies {
            self.satisfy(package, s, BTreeSet::new());
        }
        for r in &usage.nested_requirements {
            self.requirement_usage(package, r);
        }
    }

    fn satisfy(&mut self, package: &'a str, statement: &'a SatisfyStmt, parts: BTreeSet<&'a str>) {
        self.satisfied.push(Satisfied {
            package,
            statement,
            parts,
        });
    }

    /// The definition of the requirement that a `satisfy` names: by its name or that of a usage.
    fn definition(&self, satisfied: &Satisfied<'a>) -> &'a str {
        let written = &satisfied.statement.requirement;
        let name = last(written);
        let package = match written.split_once("::") {
            Some((package, _)) => package,
            None => satisfied.package,
        };
        let usages = || self.usages.iter().filter(|(_, usage, _)| *usage == name);
        let here = usages().find(|(p, ..)| *p == package);
        let only = || usages().next().filter(|_| usages().count() == 1);
        here.or_else(only)
            .map_or(name, |(.., definition)| definition)
    }

    /// The machines of the parts that satisfy the requirement and of the users of these parts.
    fn machines_of(&self, requirement: &RequirementDef) -> Vec<Machine<'a>> {
        let names = [Some(&requirement.name), requirement.short_name.as_ref()];
        let mut parts = BTreeSet::new();
        for s in &self.satisfied {
            if names.contains(&Some(&self.definition(s).to_string())) {
                parts.extend(&s.parts);
                parts.extend(self.named(s.statement.by.as_deref()));
            }
        }
        let mut open: Vec<&str> = parts.iter().copied().collect();
        while let Some(part) = open.pop() {
            let users = self.users.get(part).into_iter().flatten();
            open.extend(users.filter(|u| parts.insert(u)));
        }
        parts.iter().flat_map(|p| self.machines(p)).collect()
    }

    /// The parts that `by <path>` means: a definition, or the types of the usage at its end.
    fn named(&self, by: Option<&'a str>) -> BTreeSet<&'a str> {
        let end = by.and_then(|by| path_names(by).pop()).map_or("", last);
        let mut parts = self.types.get(end).cloned().unwrap_or_default();
        parts.extend(self.parts.get_key_value(end).map(|(name, _)| *name));
        parts
    }

    fn machines(&self, part: &str) -> Vec<Machine<'a>> {
        let about = |d: &&&StateDef| d.subject_type.as_deref().is_some_and(|s| last(s) == part);
        let defs = self.state_defs.values().filter(about);
        let mut machines: Vec<Machine> = defs.map(|d| Machine::Def(d)).collect();
        for exhibited in self.parts.get(part).iter().flat_map(|p| &p.exhibit_states) {
            let ty = exhibited.type_name.as_ref().unwrap_or(&exhibited.name);
            let def = self.state_defs.get(last(ty));
            machines.extend(def.map(|d| Machine::Def(d)));
            machines.push(Machine::InPart(exhibited));
        }
        machines
    }
}
