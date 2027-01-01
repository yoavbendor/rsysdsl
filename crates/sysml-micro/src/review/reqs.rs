//! The requirements of a script, and the values of items that they name.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::expr::{parse_expr, BinOp, Expr};
use sysml_ir::names::{last, owner_and_name};

use super::{Place, ReviewedRequirement};
use crate::ast::{
    AttrDecl, AttrValue, MicroScript, PartDecl, PkgItem, PkgStmt, ReqDecl, SatisfyDecl, ScriptItem,
    UnitSpec,
};

/// A value of an item: `mass` of `Battery`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Quantity {
    pub item: String,
    pub name: String,
}

impl std::fmt::Display for Quantity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.item, self.name)
    }
}

/// What kind of value a requirement takes a quantity for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Unit(String),
    Truth,
    /// Text, or the enumeration of this name.
    Choice(String),
    Unsure,
}

pub(crate) struct Requirement<'a> {
    pub decl: &'a ReqDecl,
    pub path: String,
    pub line: usize,
    /// Each `require` as it is written, and read.
    pub formulas: Vec<(&'a str, Expr)>,
    /// Each `assume`, the same.
    pub conditions: Vec<(&'a str, Expr)>,
    /// The items that it names, the subject first.
    pub items: Vec<String>,
    pub quantities: BTreeMap<Quantity, Kind>,
    /// Names in it that are of no item: nothing says whose they are.
    pub of_nothing: Vec<String>,
    /// `satisfy` binds these of its attributes to a value of a part.
    pub bound: BTreeMap<String, Quantity>,
}

fn read(texts: &[String]) -> Vec<(&str, Expr)> {
    let texts = texts.iter().map(String::as_str);
    texts
        .filter_map(|t| Some((t, parse_expr(t).ok()?)))
        .collect()
}

/// What a name in a formula of a requirement is.
pub(crate) enum Named<'r> {
    Local(&'r AttrDecl),
    Of(Quantity),
    /// A value of an enumeration.
    Literal(String),
    Nothing,
}

/// A `verify`: when it passes, read as a requirement, and what it verifies.
pub(crate) struct Test<'a> {
    pub passes: Requirement<'a>,
    pub verifies: Vec<usize>,
}

pub(crate) struct Requirements<'a> {
    pub all: Vec<Requirement<'a>>,
    pub tests: Vec<Test<'a>>,
    /// Each `concern`: what it is about is not compared.
    pub concerns: Vec<Requirement<'a>>,
    /// The unit of a quantity that one requirement says: in `current <= limit` both have the same.
    known: BTreeMap<Quantity, Kind>,
    is_settled: bool,
    /// Every name that the script declares in a package, but for those of requirements.
    pub declared: BTreeMap<&'a str, usize>,
    pub parts: BTreeMap<&'a str, &'a PartDecl>,
}

impl<'a> Requirements<'a> {
    pub fn of(script: &'a MicroScript) -> Self {
        let mut out = Self {
            all: Vec::new(),
            tests: Vec::new(),
            concerns: Vec::new(),
            known: BTreeMap::new(),
            is_settled: false,
            declared: BTreeMap::new(),
            parts: BTreeMap::new(),
        };
        for ScriptItem::Pkg(pkg) in &script.items {
            out.read(pkg, &pkg.name);
        }
        for ScriptItem::Pkg(pkg) in &script.items {
            out.read_tests(pkg, &pkg.name);
        }
        for i in 0..out.all.len() {
            out.all[i].bound = out.bound(&out.all[i].decl.name);
        }
        out.settle();
        for i in 0..out.all.len() {
            let (quantities, of_nothing) = out.named_in(&out.all[i]);
            let items = out.items_of(&out.all[i], &quantities);
            let r = &mut out.all[i];
            (r.quantities, r.of_nothing, r.items) = (quantities, of_nothing, items);
        }
        out
    }

    /// Carries units over from value to value until nothing new is known.
    fn settle(&mut self) {
        while !self.is_settled {
            let of = self.all.iter().flat_map(|r| self.named_in(r).0);
            let is_sure =
                |(q, kind): &(Quantity, Kind)| *kind != Kind::Unsure && !self.known.contains_key(q);
            let new: Vec<_> = of.filter(is_sure).collect();
            self.is_settled = new.is_empty();
            for (q, kind) in new {
                self.known.entry(q).or_insert(kind);
            }
        }
    }

    fn read(&mut self, pkg: &'a PkgStmt, path: &str) {
        for (item, line) in pkg.items.iter().zip(&pkg.item_lines) {
            let is_req = matches!(
                item,
                PkgItem::Req(_) | PkgItem::Verify(_) | PkgItem::Concern(_)
            );
            if let Some(name) = item.name().filter(|_| !is_req) {
                self.declared.entry(name).or_insert(*line);
            }
            match item {
                PkgItem::SubPkg(sub) => self.read(sub, &format!("{path}::{}", sub.name)),
                PkgItem::Part(part) => {
                    self.parts.insert(&part.name, part);
                }
                PkgItem::Req(decl) => {
                    self.all.push(Requirement::new(decl, path, *line));
                }
                _ => {}
            }
        }
    }

    fn read_tests(&mut self, pkg: &'a PkgStmt, path: &str) {
        for (item, line) in pkg.items.iter().zip(&pkg.item_lines) {
            match item {
                PkgItem::SubPkg(sub) => self.read_tests(sub, &format!("{path}::{}", sub.name)),
                PkgItem::Concern(d) => {
                    self.concerns.push(Requirement::new(d, path, *line));
                }
                PkgItem::Verify(d) => {
                    let verified = d.verifies.iter();
                    let verifies = verified.filter_map(|(req, _)| self.named_like(last(req)));
                    let verifies = verifies.collect();
                    let passes = Requirement::new(&d.passes, path, *line);
                    self.tests.push(Test { passes, verifies });
                }
                _ => {}
            }
        }
    }

    pub fn is_modelled(&self, item: &str) -> bool {
        self.declared.contains_key(item)
    }

    /// The requirement of this name.
    pub fn named_like(&self, item: &str) -> Option<usize> {
        self.all.iter().position(|r| r.decl.name == item)
    }

    pub fn place(&self, at: usize) -> Place {
        let r = &self.all[at];
        Place {
            label: r.label().to_string(),
            line: r.line,
        }
    }

    /// The parts that say `satisfy name`.
    fn satisfied<'s>(
        &'s self,
        name: &'s str,
    ) -> impl Iterator<Item = (&'a PartDecl, &'a SatisfyDecl)> + 's {
        self.parts.values().flat_map(move |p| {
            let its = p.satisfies.iter().filter(move |s| last(&s.req) == name);
            its.map(move |s| (*p, s))
        })
    }

    fn bound(&self, req: &str) -> BTreeMap<String, Quantity> {
        let mut out = BTreeMap::new();
        for (part, satisfy) in self.satisfied(req) {
            for bind in &satisfy.bindings {
                let of = match (&bind.total, bind.expr.as_deref().map(parse_expr)) {
                    (Some(role), _) => Some(Quantity {
                        item: part.name.clone(),
                        name: format!("budget({})", role.as_str()),
                    }),
                    (_, Some(Ok(Expr::Ref(path)))) => Some(self.inside(&part.name, &path)),
                    _ => None,
                };
                if let Some(of) = of {
                    out.entry(bind.attr.clone()).or_insert(of);
                }
            }
        }
        out
    }

    /// The value `path` of `item`: of `Plate`, if it is `plate.temp` and `plate` is one.
    pub fn inside(&self, item: &str, path: &[String]) -> Quantity {
        if let [first, rest @ ..] = path {
            let mut kinds = vec![item];
            let mut seen = BTreeSet::new();
            while let Some(kind) = kinds.pop().filter(|k| !rest.is_empty() && seen.insert(*k)) {
                let Some(part) = self.parts.get(kind) else {
                    continue;
                };
                let inner = part.parts.iter().find(|u| u.name == *first);
                if let Some(inner) = inner {
                    return self.inside(last(&inner.type_name), rest);
                }
                kinds.extend(part.specializes.iter().map(|s| last(s)));
            }
        }
        Quantity {
            item: item.to_string(),
            name: path.join("."),
        }
    }

    pub fn named<'r>(&self, r: &'r Requirement<'_>, path: &[String]) -> Named<'r> {
        let subject = r.decl.subject.as_deref().map(last);
        let (first, rest) = (&path[0], &path[1..]);
        if rest.is_empty() {
            if let Some(attr) = r.decl.attrs.iter().find(|a| a.name == *first) {
                return match r.bound.get(first) {
                    Some(of) => Named::Of(of.clone()),
                    None => Named::Local(attr),
                };
            }
            if let Some((kind, _)) = owner_and_name(first) {
                return Named::Literal(last(kind).to_string());
            }
            let of = subject.map(|s| Named::Of(self.inside(s, path)));
            return of.unwrap_or(Named::Nothing);
        }
        let actor = r.actor(first);
        let of = match subject {
            _ if actor.is_some() => actor.map(|of| (of, rest)),
            Some(s) if first == "subject" || is_usage_of(first, s) => Some((s, rest)),
            _ if self.is_modelled(last(first)) || first.starts_with(char::is_uppercase) => {
                Some((last(first), rest))
            }
            Some(s) => Some((s, path)),
            None => None,
        };
        of.map_or(Named::Nothing, |(item, path)| {
            Named::Of(self.inside(item, path))
        })
    }

    /// The values that `r` says have to be seen from outside.
    pub fn exposed(&self, r: &Requirement<'_>) -> Vec<Quantity> {
        let named = r.decl.exposes.iter().map(|path| self.named(r, path));
        named
            .filter_map(|n| match n {
                Named::Of(q) => Some(q),
                _ => None,
            })
            .collect()
    }

    pub fn named_in(&self, r: &Requirement<'_>) -> (BTreeMap<Quantity, Kind>, Vec<String>) {
        let mut out = (BTreeMap::new(), Vec::new());
        for (_, formula) in r.formulas.iter().chain(&r.conditions) {
            self.condition(r, formula, &mut out);
        }
        for q in self.exposed(r) {
            let kind = self.known.get(&q).cloned().unwrap_or(Kind::Unsure);
            out.0.entry(q).or_insert(kind);
        }
        for a in r.decl.attrs.iter().filter(|a| a.type_name.is_none()) {
            if let AttrValue::Expr(value) = &a.value {
                let kind = unit_text(a).map_or(Kind::Unsure, Kind::Unit);
                if let Ok(value) = parse_expr(value) {
                    self.values(r, &value, &kind, &mut out);
                }
            }
        }
        out
    }

    /// Reads what is true or false.
    fn condition(
        &self,
        r: &Requirement<'_>,
        e: &Expr,
        out: &mut (BTreeMap<Quantity, Kind>, Vec<String>),
    ) {
        match e {
            Expr::Not(inner) => self.condition(r, inner, out),
            Expr::Bin(BinOp::And | BinOp::Or, a, b) => {
                self.condition(r, a, out);
                self.condition(r, b, out);
            }
            Expr::If(c, a, b) => [c, a, b].iter().for_each(|e| self.condition(r, e, out)),
            Expr::Bin(_, a, b) => {
                let kind = self.kind(r, a).or_else(|| self.kind(r, b));
                let is_truth = || self.is_truth(r, a) || self.is_truth(r, b);
                let kind = kind.or_else(|| is_truth().then_some(Kind::Truth));
                let kind = kind.unwrap_or_else(|| self.shared_kind(r, a, b));
                self.values(r, a, &kind, out);
                self.values(r, b, &kind, out);
            }
            _ => self.values(r, e, &Kind::Truth, out),
        }
    }

    /// Two values that `r` compares, where nothing says the unit of either.
    pub fn without_unit(&self, r: &Requirement<'_>) -> Vec<(Quantity, Quantity)> {
        let mut out = Vec::new();
        let mut open: Vec<_> = r
            .formulas
            .iter()
            .chain(&r.conditions)
            .map(|f| &f.1)
            .collect();
        while let Some(e) = open.pop() {
            match e {
                Expr::Bin(BinOp::And | BinOp::Or, a, b) => open.extend([&**b, &**a]),
                Expr::Not(a) => open.push(a),
                Expr::If(c, a, b) => open.extend([&**b, &**a, &**c]),
                Expr::Bin(_, a, b) => {
                    let of = |e: &Expr| match e {
                        Expr::Ref(path) => match self.named(r, path) {
                            Named::Of(q) => Some(q),
                            _ => None,
                        },
                        _ => None,
                    };
                    let is_known = |q: &Quantity| {
                        self.known.contains_key(q) || self.declared_value(q).is_some()
                    };
                    let both = of(a).zip(of(b));
                    out.extend(both.filter(|(a, b)| !is_known(a) && !is_known(b)));
                }
                _ => {}
            }
        }
        out
    }

    /// What two values that are compared are, if neither says it here: as another requirement has it
    /// for one of them.
    fn shared_kind(&self, r: &Requirement<'_>, a: &Expr, b: &Expr) -> Kind {
        let of = |e: &Expr| match e {
            Expr::Ref(path) => match self.named(r, path) {
                Named::Of(q) => Some(q),
                _ => None,
            },
            _ => None,
        };
        let plain = Kind::Unit("1".into());
        let Some((a, b)) = of(a).zip(of(b)) else {
            return plain;
        };
        let known = self.known.get(&a).or_else(|| self.known.get(&b));
        match known {
            Some(kind) => kind.clone(),
            None if self.is_settled => plain,
            None => Kind::Unsure,
        }
    }

    /// Reads values that are of `kind` where they are added or compared.
    fn values(
        &self,
        r: &Requirement<'_>,
        e: &Expr,
        kind: &Kind,
        out: &mut (BTreeMap<Quantity, Kind>, Vec<String>),
    ) {
        match e {
            Expr::Ref(path) => match self.named(r, path) {
                Named::Of(q) => {
                    let known = out.0.entry(q).or_insert(Kind::Unsure);
                    if *known == Kind::Unsure {
                        *known = kind.clone();
                    }
                }
                Named::Nothing => out.1.push(path.join(".")),
                Named::Local(_) | Named::Literal(_) => {}
            },
            Expr::Neg(e) | Expr::WithUnit(e, _) => self.values(r, e, kind, out),
            // `not mass > 5.0 [kg]` is `(not mass) > 5.0 [kg]`; the checks of every model tell it.
            Expr::Not(e) if matches!(kind, Kind::Unit(unit) if unit != "1") => {
                self.values(r, e, kind, out);
            }
            Expr::Bin(BinOp::Add | BinOp::Sub, a, b) | Expr::Range(a, b) => {
                self.values(r, a, kind, out);
                self.values(r, b, kind, out);
            }
            Expr::Bin(BinOp::Mul | BinOp::Div, a, b) => {
                let plain = |e: &Expr| matches!(e, Expr::Num { .. });
                let of_a = if plain(b) { kind } else { &Kind::Unsure };
                let of_b = if plain(a) { kind } else { &Kind::Unsure };
                self.values(r, a, of_a, out);
                self.values(r, b, of_b, out);
            }
            Expr::Call(name, args) => {
                let same = matches!(last(name), "min" | "max" | "abs" | "clamp");
                let kind = if same { kind } else { &Kind::Unsure };
                args.iter().for_each(|a| self.values(r, a, kind, out));
            }
            Expr::Bin(..) | Expr::Not(_) | Expr::If(..) => self.condition(r, e, out),
            _ => {}
        }
    }

    /// Whether `e` says that it is true or false.
    fn is_truth(&self, r: &Requirement<'_>, e: &Expr) -> bool {
        use BinOp::{Add, Div, Mul, Sub};
        let is_declared = |a: &AttrDecl| a.type_name.as_deref() == Some("Boolean");
        match e {
            Expr::Bool(_) | Expr::Not(_) => true,
            Expr::Bin(op, ..) => !matches!(op, Add | Sub | Mul | Div),
            Expr::If(_, a, b) => self.is_truth(r, a) || self.is_truth(r, b),
            Expr::Ref(path) => match self.named(r, path) {
                Named::Local(a) => is_declared(a),
                Named::Of(q) => self.declared_value(&q).is_some_and(is_declared),
                _ => false,
            },
            _ => false,
        }
    }

    /// The kind that `e` says it is of.
    fn kind(&self, r: &Requirement<'_>, e: &Expr) -> Option<Kind> {
        match e {
            Expr::WithUnit(_, unit) => Some(Kind::Unit(unit.clone())),
            Expr::Bool(_) => Some(Kind::Truth),
            Expr::Str(_) => Some(Kind::Choice("String".into())),
            Expr::Ref(path) => match self.named(r, path) {
                Named::Local(a) => unit_text(a).map(Kind::Unit),
                Named::Literal(of) => Some(Kind::Choice(of)),
                Named::Of(q) => {
                    let attr = self.declared_value(&q).or_else(|| {
                        let own = r
                            .decl
                            .attrs
                            .iter()
                            .find(|a| path.len() == 1 && a.name == path[0]);
                        own
                    })?;
                    unit_text(attr).map(Kind::Unit)
                }
                Named::Nothing => None,
            },
            Expr::Neg(e) => self.kind(r, e),
            Expr::Bin(BinOp::Add | BinOp::Sub, a, b) => self.kind(r, a).or_else(|| self.kind(r, b)),
            Expr::Bin(BinOp::Mul | BinOp::Div, a, b) => match (self.kind(r, a), self.kind(r, b)) {
                (Some(kind), None) if matches!(**b, Expr::Num { .. }) => Some(kind),
                (None, Some(kind)) if matches!(**a, Expr::Num { .. }) => Some(kind),
                (None, None) => None,
                _ => Some(Kind::Unsure),
            },
            Expr::Call(name, args) if matches!(last(name), "min" | "max" | "abs" | "clamp") => {
                args.iter().find_map(|a| self.kind(r, a))
            }
            Expr::Call(..) => Some(Kind::Unsure),
            _ => None,
        }
    }

    /// The declaration of `q` in the part that is modelled, or in what it specializes.
    pub fn declared_value(&self, q: &Quantity) -> Option<&'a AttrDecl> {
        let mut kinds = vec![q.item.as_str()];
        let mut seen = BTreeSet::new();
        while let Some(kind) = kinds.pop().filter(|k| seen.insert(k.to_string())) {
            let Some(part) = self.parts.get(kind) else {
                continue;
            };
            if let Some(attr) = part.attrs.iter().find(|a| a.name == q.name) {
                return Some(attr);
            }
            kinds.extend(part.specializes.iter().map(|s| last(s)));
        }
        None
    }

    /// The truth or choice that the design gives to `q`: `true`, `Off`, a text.
    pub fn choice(&self, q: &Quantity) -> Option<String> {
        let AttrValue::Expr(value) = &self.declared_value(q)?.value else {
            return None;
        };
        match parse_expr(value).ok()? {
            Expr::Bool(b) => Some(b.to_string()),
            Expr::Str(text) => Some(format!("\"{text}\"")),
            Expr::Ref(path) => owner_and_name(&path[0]).map(|(_, name)| name.to_string()),
            _ => None,
        }
    }

    /// "`Drone.mass` is 50.0 [kg]"
    pub fn told(&self, q: &Quantity) -> String {
        let value = self.declared_value(q);
        let text = value.map_or(String::new(), |a| match &a.value {
            AttrValue::Expr(v) => v.clone(),
            _ => String::new(),
        });
        let unit = value.and_then(unit_text).filter(|u| u != "1");
        let unit = unit.map_or(String::new(), |u| format!(" [{u}]"));
        format!("`{q}` is {text}{unit}")
    }

    fn items_of(&self, r: &Requirement<'_>, named: &BTreeMap<Quantity, Kind>) -> Vec<String> {
        let subject = r.decl.subject.as_deref().map(last);
        let owners = self.satisfied(&r.decl.name).map(|(p, _)| p.name.as_str());
        let quantities = named.keys().map(|q| q.item.as_str());
        let mut out: Vec<String> = Vec::new();
        for item in subject.into_iter().chain(quantities).chain(owners) {
            if !out.iter().any(|i| i == item) {
                out.push(item.to_string());
            }
        }
        out
    }

    pub fn reviewed(&self) -> Vec<ReviewedRequirement> {
        let label_of = |name: &String| {
            let known = self.named_like(last(name)).map(|at| self.all[at].label());
            known.unwrap_or(name).to_string()
        };
        let all = self.all.iter();
        let tests_of = |at: usize| {
            let tests = self.tests.iter().filter(move |t| t.verifies.contains(&at));
            tests.map(|t| t.passes.decl.name.clone()).collect()
        };
        all.enumerate()
            .map(|(at, r)| ReviewedRequirement {
                label: r.label().to_string(),
                name: r.decl.name.clone(),
                line: r.line,
                text: r.text(),
                items: r.items.clone(),
                is_testable: r.is_testable(),
                comes_from: r.decl.refines.iter().map(label_of).collect(),
                stakeholders: r.decl.stakeholders.iter().map(|(_, t)| t.clone()).collect(),
                verified_by: tests_of(at),
                is_compared: !r.formulas.is_empty() && super::limits::statements(self, r).is_all,
            })
            .collect()
    }
}

impl<'a> Requirement<'a> {
    fn new(decl: &'a ReqDecl, package: &str, line: usize) -> Self {
        Self {
            decl,
            path: format!("{package}::{}", decl.name),
            line,
            formulas: read(&decl.requires),
            conditions: read(&decl.assumes),
            items: Vec::new(),
            quantities: BTreeMap::new(),
            of_nothing: Vec::new(),
            bound: BTreeMap::new(),
        }
    }

    /// What the actor `name` is.
    pub fn actor(&self, name: &str) -> Option<&'a str> {
        let actor = self.decl.actors.iter().find(|(actor, _)| actor == name);
        actor.map(|(_, of)| last(of))
    }

    /// The types of its actors and stakeholders.
    pub fn people(&self) -> impl Iterator<Item = &'a String> {
        let all = self.decl.stakeholders.iter().chain(&self.decl.actors);
        all.map(|(_, of)| of)
    }

    /// How people call it: by its ID.
    pub fn label(&self) -> &str {
        self.decl.id.as_deref().unwrap_or(&self.decl.name)
    }

    pub fn text(&self) -> String {
        let said = self.decl.doc.as_deref().or(self.decl.rationale.as_deref());
        said.unwrap_or_default().to_string()
    }

    pub fn is_testable(&self) -> bool {
        !(self.decl.requires.is_empty()
            && self.decl.logic_lines.is_empty()
            && self.decl.exposes.is_empty())
    }

    pub fn is_strict(&self) -> bool {
        self.decl.strength.as_deref().unwrap_or("required") == "required"
    }
}

/// `battery` is how one `Battery` is called.
pub(crate) fn is_usage_of(name: &str, item: &str) -> bool {
    let mut letters = item.chars();
    let first = letters.next().map(|c| c.to_ascii_lowercase());
    name.chars().next() == first && name.get(1..) == Some(letters.as_str())
}

pub(crate) fn unit_text(a: &AttrDecl) -> Option<String> {
    match &a.unit {
        Some(UnitSpec::Symbol(unit)) => Some(unit.clone()),
        Some(UnitSpec::Dimensionless) => Some("1".into()),
        _ => None,
    }
}
