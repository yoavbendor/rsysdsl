//! Which definition a name means, by SysML's rules, and models in which every definition has a
//! name of its own.
//!
//! `Left::Motor` and `Right::Motor` are two definitions. [`unique_names`] finds what each reference
//! means (the package it is in, the packages around that one, their imports) and gives definitions
//! that share a name their full path as name (`Left::Motor` as one plain name). After that, a
//! lookup by the last name cannot confuse them. Every analysis starts with it ([`analyze`]) and
//! writes the path with `::` in its report.

mod inner;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::names::{bare, last, path_as_name, segments, unquoted};
use crate::rust_names::Meanings;
use crate::scope_visit::{visit, Place};
use crate::{Import, ImportWildcard, Model, Package, PackageMember, PartDef, Visibility};

pub use inner::move_inner_definitions;

/// A model in which no two definitions share a name.
pub struct Scoped<'a> {
    pub model: Cow<'a, Model>,
    /// References that can mean several definitions, or none that the package can see. Each says
    /// where it is and what it could mean. They are left as they are, and then name nothing.
    pub ambiguous: Vec<String>,
    /// The definitions that were renamed: full path and new name.
    renamed: BTreeMap<String, String>,
    /// The same by the new name.
    paths: BTreeMap<String, String>,
}

/// `model` with a name of its own for every definition; the same model when it is so already.
pub fn unique_names(model: &Model) -> Scoped<'_> {
    let names = Names::new(model);
    let mut copy = model.clone();
    let mut renamed = names.shared();
    let own = names.own_by_name();
    visit(&mut copy, &mut |scope, place| {
        let mut see = |name: &str| {
            if name.contains("::") {
                renamed.extend(names.shadowed_by_unknown(&own, scope, name));
            }
        };
        match place {
            Place::Definition(_) => {}
            Place::Reference(name) => see(name),
            Place::Formula(f) => f.names().iter().for_each(|n| see(n.text)),
        }
    });
    let renamed = new_names(renamed);
    if renamed.is_empty() {
        return Scoped {
            model: Cow::Borrowed(model),
            ambiguous: Vec::new(),
            renamed,
            paths: BTreeMap::new(),
        };
    }
    let mut ambiguous = Vec::new();
    visit(&mut copy, &mut |scope, place| {
        let mut rename = Rename {
            names: &names,
            renamed: &renamed,
            ambiguous: &mut ambiguous,
            scope,
        };
        match place {
            Place::Definition(name) => rename.definition(name),
            Place::Reference(text) => replace_name(text, |name| rename.new_name(name)),
            Place::Formula(f) => f.rename_definitions(|name| rename.new_name(name)),
        }
    });
    ambiguous.sort();
    ambiguous.dedup();
    let by_name = |(path, name): (&String, &String)| (name.clone(), path.clone());
    Scoped {
        model: Cow::Owned(copy),
        ambiguous,
        paths: renamed.iter().map(by_name).collect(),
        renamed,
    }
}

/// A name that is used where nothing imports what it means.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OutOfSight {
    /// The package that uses it.
    pub scope: String,
    pub name: String,
    /// The package that has the only definition with that name.
    pub package: String,
}

/// The names that one definition of `model` has, used where its package is not imported.
pub fn out_of_sight(model: &Model) -> BTreeSet<OutOfSight> {
    let names = Names::new(model);
    let own = names.own_by_name();
    let mut found = BTreeSet::new();
    visit(&mut model.clone(), &mut |scope, place| {
        let Place::Reference(text) = place else {
            return;
        };
        let Some([path]) = own.get(bare(last(text))).map(Vec::as_slice) else {
            return;
        };
        if names.meaning(scope, text) == Meaning::Unknown {
            found.insert(OutOfSight {
                scope: scope.to_string(),
                name: text.clone(),
                package: parent(path).unwrap_or_default().to_string(),
            });
        }
    });
    found
}

/// Writes the full path of each short name that `meanings` explains, in the packages where the
/// rules of SysML do not find that definition: the package does not import it, or finds another.
/// A name that no definition of the model has stays: it is of a library that is not there.
pub(crate) fn write_paths(model: &mut Model, meanings: &Meanings) {
    let copy = model.clone();
    let names = Names::new(&copy);
    let known: BTreeSet<&str> = names.definitions().map(|(path, _)| last(path)).collect();
    let mut unclear = Meanings::new();
    for (package, own) in meanings {
        for (name, path) in own {
            let is_found = names.meaning(package, name) == Meaning::Is(path.clone());
            if known.contains(name.as_str()) && !is_found {
                let of_package = unclear.entry(package.clone()).or_default();
                of_package.insert(name.clone(), path.clone());
            }
        }
    }
    if unclear.is_empty() {
        return;
    }
    let path_of = |scope: &str, text: &str| -> Option<String> {
        let mut scopes = std::iter::successors(Some(scope), |s| parent(s));
        let package = scopes.find(|s| meanings.contains_key(*s))?;
        let (name, rest) = text.split_at(text.find("::").unwrap_or(text.len()));
        Some(unclear.get(package)?.get(name)?.clone() + rest)
    };
    visit(model, &mut |scope, place| match place {
        Place::Definition(_) => {}
        Place::Reference(text) => replace_name(text, |name| path_of(scope, name)),
        Place::Formula(f) => f.rename_definitions(|name| path_of(scope, name)),
    });
}

/// Each path with a name for it that no other has.
fn new_names(paths: BTreeSet<String>) -> BTreeMap<String, String> {
    let mut taken = BTreeSet::new();
    let mut with_name = |path: String| {
        let mut name = path_as_name(&path);
        while !taken.insert(name.clone()) {
            name.push('_');
        }
        (path, name)
    };
    paths.into_iter().map(&mut with_name).collect()
}

/// The report that `analysis` makes of `model`, with every name meaning one definition.
pub fn analyze<T>(model: &Model, analysis: impl FnOnce(&Model) -> T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let scoped = unique_names(model);
    let report = analysis(&scoped.model);
    if scoped.renamed.is_empty() {
        return report;
    }
    let value = serde_json::to_value(&report).map(|v| scoped.readable_value(v));
    value.and_then(serde_json::from_value).unwrap_or(report)
}

impl Scoped<'_> {
    /// `text` of a report with `Left::Motor` in place of the new name.
    pub fn readable(&self, text: &str) -> String {
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find(is_word) {
            let end = rest[start..].find(|c| !is_word(c));
            let (before, tail) = rest.split_at(start);
            let (word, after) = tail.split_at(end.unwrap_or(tail.len()));
            out += before;
            match self.paths.get(word) {
                Some(path) => {
                    let scope = parent(path).filter(|p| !p.is_empty());
                    // `Left::` can stand before it already.
                    let start = scope.and_then(|s| out.strip_suffix("::")?.strip_suffix(s));
                    if let Some(length) = start.map(str::len) {
                        out.truncate(length);
                    }
                    out += path;
                }
                None => out += word,
            }
            rest = after;
        }
        out + rest
    }

    /// [`Self::readable`] for every text in `value`.
    fn readable_value(&self, value: Value) -> Value {
        let each = |v| self.readable_value(v);
        match value {
            Value::String(text) => Value::String(self.readable(&text)),
            Value::Array(list) => list.into_iter().map(each).collect(),
            Value::Object(fields) => {
                let fields = fields.into_iter();
                fields.map(|(k, v)| (self.readable(&k), each(v))).collect()
            }
            other => other,
        }
    }

    /// The name in [`Self::model`] of the definition that a user calls `name`.
    pub fn name_of<'n>(&'n self, name: &'n str) -> &'n str {
        self.renamed.get(name).map_or(name, String::as_str)
    }

    /// The full paths of the definitions that share their name with another one.
    pub fn shared(&self) -> impl Iterator<Item = &str> {
        self.renamed.keys().map(String::as_str)
    }

    /// The model with the names as they are written in SysML, but with the full path wherever it
    /// means a definition that shares its name.
    pub fn with_paths(&self) -> Model {
        self.as_written(self.model.clone().into_owned())
    }

    /// `model`, made from [`Self::model`], with the names as they are written in SysML.
    pub fn as_written(&self, mut model: Model) -> Model {
        if !self.renamed.is_empty() {
            visit(&mut model, &mut |_, place| match place {
                Place::Definition(name) => {
                    let path = self.readable(name);
                    if path != *name {
                        *name = last(&path).to_string();
                    }
                }
                Place::Reference(name) => *name = self.readable(name),
                Place::Formula(f) => *f = self.readable(f).into(),
            });
        }
        model
    }
}

/// What a name means where it is written.
#[derive(Debug, PartialEq)]
enum Meaning {
    /// The full path of a package or definition.
    Is(String),
    Several(BTreeSet<String>),
    Unknown,
}

/// A package or a definition.
#[derive(Default)]
struct Namespace<'a> {
    imports: Vec<&'a Import>,
    /// The definitions this one specializes: their members are its members.
    bases: &'a [String],
    /// A path can be both: see [`move_inner_definitions`].
    is_package: bool,
    is_definition: bool,
    /// In the library of the tool.
    library: bool,
}

/// Every package and definition of a model by full path.
struct Names<'a> {
    all: BTreeMap<String, Namespace<'a>>,
    /// The full path of a definition by the package and short name (`<'R1'>`).
    by_short: BTreeMap<String, String>,
}

/// The path of the member `name` of `scope`; the root is the empty path.
pub(crate) fn join(scope: &str, name: &str) -> String {
    match bare(name) {
        name if scope.is_empty() => name.to_string(),
        name => format!("{scope}::{name}"),
    }
}

fn parent(path: &str) -> Option<&str> {
    match path.rsplit_once("::") {
        Some((parent, _)) => Some(parent),
        None if path.is_empty() => None,
        None => Some(""),
    }
}

impl<'a> Names<'a> {
    fn new(model: &'a Model) -> Self {
        let mut names = Names {
            all: BTreeMap::new(),
            by_short: BTreeMap::new(),
        };
        for p in &model.packages {
            names.add_package("", p, false);
        }
        names
    }

    fn add_package(&mut self, scope: &str, p: &'a Package, library: bool) {
        let path = join(scope, &p.name);
        let library = library || p.name.starts_with("SysmlStd");
        let own = self.all.entry(path.clone()).or_default();
        own.is_package = true;
        own.library = library;
        own.imports.extend(&p.imports);
        for m in &p.members {
            match m {
                PackageMember::Package(sub) => self.add_package(&path, sub, library),
                PackageMember::PartDef(d) => self.add_part(&path, d, library),
                _ => {
                    if let Some((name, short)) = definition_name(m) {
                        self.add(&path, name, short, &[], library);
                    }
                }
            }
        }
    }

    fn add_part(&mut self, scope: &str, d: &'a PartDef, library: bool) {
        self.add(scope, &d.name, None, &d.specializes, library);
        let path = join(scope, &d.name);
        for a in &d.attribute_defs {
            self.add(&path, &a.name, None, &[], library);
        }
        for e in &d.enum_defs {
            self.add(&path, &e.name, None, &[], library);
        }
    }

    fn add(
        &mut self,
        scope: &str,
        name: &str,
        short: Option<&str>,
        bases: &'a [String],
        library: bool,
    ) {
        let path = join(scope, name);
        if let Some(short) = short {
            self.by_short.insert(join(scope, short), path.clone());
        }
        let own = self.all.entry(path).or_default();
        own.library = library;
        own.is_definition = true;
        own.bases = bases;
    }

    /// The definitions that share their name or short name with another one. Those of the tool's
    /// library keep their names: the analyses know them by those.
    fn shared(&self) -> BTreeSet<String> {
        let mut by_name: BTreeMap<&str, BTreeSet<&String>> = BTreeMap::new();
        for (path, _) in self.definitions() {
            by_name.entry(last(path)).or_default().insert(path);
        }
        for (short, path) in &self.by_short {
            by_name.entry(last(short)).or_default().insert(path);
        }
        let shared = by_name.into_values().filter(|paths| paths.len() > 1);
        let own = |path: &&String| !self.all[*path].library;
        shared.flatten().filter(own).cloned().collect()
    }

    fn definitions(&self) -> impl Iterator<Item = (&String, &Namespace<'a>)> {
        self.all.iter().filter(|(_, n)| n.is_definition)
    }

    /// The paths of the definitions with each name, without the tool's library.
    fn own_by_name(&self) -> BTreeMap<&str, Vec<&String>> {
        let mut own: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
        for (path, _) in self.definitions().filter(|(_, n)| !n.library) {
            own.entry(last(path)).or_default().push(path);
        }
        own
    }

    /// Definitions of the model that `text`, a qualified name of something that is not in the
    /// model, would be taken for: `Bridge :> SysmlStdNet::Bridge` without the library.
    fn shadowed_by_unknown(
        &self,
        own: &BTreeMap<&str, Vec<&String>>,
        scope: &str,
        text: &str,
    ) -> Vec<String> {
        let Some(same) = own.get(bare(last(text))) else {
            return Vec::new();
        };
        let head = segments(text)[0];
        // A member of something known is a feature or an enumeration value.
        let known = |name| self.meaning(scope, name) != Meaning::Unknown;
        if known(text) || known(head) {
            return Vec::new();
        }
        same.iter().map(|path| path.to_string()).collect()
    }

    /// What the qualified name `text` means in `scope`. `Deep::Noise` is also understood where
    /// `Deep` cannot be seen, if one definition has a path that ends so.
    fn meaning(&self, scope: &str, text: &str) -> Meaning {
        match self.by_path(scope, text) {
            Meaning::Unknown if segments(text).len() > 1 => {
                let end = format!("::{}", unquoted(text));
                let ends = |path: &&String| path.ends_with(&end);
                let paths = self.definitions().map(|(path, _)| path);
                one(paths.filter(ends).cloned().collect())
            }
            found => found,
        }
    }

    fn by_path(&self, scope: &str, text: &str) -> Meaning {
        let names = segments(text);
        let mut names = names.iter().map(|n| bare(n)).peekable();
        let mut found = match names.next_if_eq(&"$") {
            Some(_) => Meaning::Is(String::new()),
            None => self.lookup(scope, names.next().unwrap_or_default()),
        };
        for name in names {
            let Meaning::Is(path) = found else { break };
            found = one(self.members(&path, name, false, &mut BTreeSet::new()));
        }
        found
    }

    /// What the single name `name` means in `scope`: the nearest package that has it decides.
    fn lookup(&self, scope: &str, name: &str) -> Meaning {
        let mut at = Some(scope);
        while let Some(path) = at {
            match one(self.members(path, name, true, &mut BTreeSet::new())) {
                Meaning::Unknown => at = parent(path),
                found => return found,
            }
        }
        Meaning::Unknown
    }

    /// The members of `path` called `name`: its own, else inherited ones, else imported ones.
    /// From outside (`inside` is false) only public imports count.
    fn members(
        &self,
        path: &str,
        name: &str,
        inside: bool,
        seen: &mut BTreeSet<String>,
    ) -> BTreeSet<String> {
        let own = join(path, name);
        if self.all.contains_key(&own) {
            return BTreeSet::from([own]);
        }
        if let Some(own) = self.by_short.get(&own) {
            return BTreeSet::from([own.clone()]);
        }
        let mut found = BTreeSet::new();
        let Some(space) = self.all.get(path).filter(|_| seen.insert(path.to_string())) else {
            return found;
        };
        for base in space.bases {
            if let Meaning::Is(base) = self.meaning(parent(path).unwrap_or(""), base) {
                found.extend(self.members(&base, name, false, seen));
            }
        }
        if !found.is_empty() {
            return found;
        }
        for import in &space.imports {
            if inside || import.visibility == Visibility::Public {
                found.extend(self.imported(path, import, name, seen));
            }
        }
        found
    }

    fn imported(
        &self,
        path: &str,
        import: &Import,
        name: &str,
        seen: &mut BTreeSet<String>,
    ) -> BTreeSet<String> {
        let Some(target) = self.import_target(path, &import.target) else {
            return BTreeSet::new();
        };
        match import.wildcard {
            ImportWildcard::None if last(&target) == name => BTreeSet::from([target]),
            ImportWildcard::None => BTreeSet::new(),
            ImportWildcard::Star => self.members(&target, name, false, seen),
            ImportWildcard::RecursiveStar => {
                let inner = format!("{target}::");
                let packages = self.all.iter().filter(|(_, n)| n.is_package);
                let below = packages.filter(|(p, _)| **p == target || p.starts_with(&inner));
                below
                    .flat_map(|(p, _)| self.members(p, name, false, seen))
                    .collect()
            }
        }
    }

    /// The target of an import: a path from the root, or from a package around `path`.
    fn import_target(&self, path: &str, target: &str) -> Option<String> {
        let target = unquoted(target);
        let target = target.trim_start_matches("$::").trim_end_matches("::*");
        let mut at = Some(path);
        while let Some(scope) = at {
            let candidate = match scope {
                "" => target.to_string(),
                _ => format!("{scope}::{target}"),
            };
            if self.all.contains_key(&candidate) {
                return Some(candidate);
            }
            at = parent(scope);
        }
        None
    }
}

fn one(mut found: BTreeSet<String>) -> Meaning {
    match found.len() {
        0 => Meaning::Unknown,
        1 => Meaning::Is(found.pop_first().unwrap_or_default()),
        _ => Meaning::Several(found),
    }
}

/// The name and short name of what a reference can name, parts aside.
fn definition_name(m: &PackageMember) -> Option<(&str, Option<&str>)> {
    Some(match m {
        PackageMember::PortDef(d) => (&d.name, None),
        PackageMember::InterfaceDef(d) => (&d.name, None),
        PackageMember::ConnectionDef(d) => (&d.name, None),
        PackageMember::ItemDef(d) => (&d.name, None),
        PackageMember::EnumDef(d) => (&d.name, None),
        PackageMember::AttributeDef(d) => (&d.name, None),
        PackageMember::ActionDef(d) => (&d.name, None),
        PackageMember::StateDef(d) => (&d.name, None),
        PackageMember::RequirementDef(d) | PackageMember::ConcernDef(d) => {
            (&d.name, d.short_name.as_deref())
        }
        PackageMember::RequirementUsage(d) => (&d.name, d.short_name.as_deref()),
        PackageMember::VerificationDef(d) => (&d.name, None),
        PackageMember::CalcDef(d) | PackageMember::CalcUsage(d) => {
            (&d.name, d.short_name.as_deref())
        }
        PackageMember::AnalysisDef(d) => (&d.name, None),
        PackageMember::MetadataDef(d) => (&d.name, None),
        PackageMember::FlowDef(d) => (&d.name, None),
        PackageMember::ViewDef(d) => (&d.name, None),
        PackageMember::PartDef(_)
        | PackageMember::Package(_)
        | PackageMember::PartUsage(_)
        | PackageMember::AnalysisUsage(_)
        | PackageMember::AttributeUsage(_)
        | PackageMember::ViewUsage(_)
        | PackageMember::Satisfy(_)
        | PackageMember::NotSatisfy(_)
        | PackageMember::Derivation(_)
        | PackageMember::FlowUsage(_)
        | PackageMember::Allocation(_) => return None,
    })
}

/// Gives the definition in `text` its new name. `text` is a name, or a path of features that
/// begins with one: `Left::Car.motor`.
fn replace_name(text: &mut String, new: impl FnOnce(&str) -> Option<String>) {
    let end = text.find('.').unwrap_or(text.len());
    if let Some(name) = new(&text[..end]) {
        text.replace_range(..end, &name);
    }
}

struct Rename<'a> {
    names: &'a Names<'a>,
    renamed: &'a BTreeMap<String, String>,
    ambiguous: &'a mut Vec<String>,
    scope: &'a str,
}

impl Rename<'_> {
    fn definition(&self, name: &mut String) {
        if let Some(new) = self.renamed.get(&join(self.scope, name)) {
            *name = new.clone();
        }
    }

    /// The new name of what `text` means, or of the definition it begins with
    /// (`Left::Mode::idle`); `None` when it keeps its name.
    fn new_name(&mut self, text: &str) -> Option<String> {
        let parts = segments(text);
        for n in (1..=parts.len()).rev() {
            let name = parts[..n].join("::");
            match self.names.meaning(self.scope, &name) {
                Meaning::Is(path) => {
                    let new = self.renamed.get(&path)?;
                    let rest = parts[n..].iter().map(|p| format!("::{p}"));
                    return Some(new.clone() + &rest.collect::<String>());
                }
                Meaning::Several(paths) => {
                    self.report(&name, paths.iter());
                    return None;
                }
                Meaning::Unknown => {}
            }
        }
        if parts.len() == 1 {
            let same = |p: &&String| last(p) == bare(parts[0]);
            let could: Vec<&String> = self.renamed.keys().filter(same).collect();
            if !could.is_empty() {
                self.report(parts[0], could.into_iter());
            }
        }
        None
    }

    fn report<'p>(&mut self, name: &str, paths: impl Iterator<Item = &'p String>) {
        let paths: Vec<String> = paths.map(|p| format!("`{p}`")).collect();
        self.ambiguous.push(format!(
            "`{name}` in `{}` can mean {}: write the full name",
            self.scope,
            paths.join(" or ")
        ));
    }
}
