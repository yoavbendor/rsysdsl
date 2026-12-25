//! Which definition a name means, by SysML's rules, and models in which every definition has a
//! name of its own.
//!
//! `Left::Motor` and `Right::Motor` are two definitions. [`unique_names`] finds what each reference
//! means (the package it is in, the packages around that one, their imports) and gives definitions
//! that share a name their full path as name (`Left::Motor` as one plain name). After that, a
//! lookup by the last name cannot confuse them. Every analysis starts with it ([`analyze`]) and
//! writes the path with `::` in its report.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::names::{last, path_as_name, segments};
use crate::rust_names::Meanings;
use crate::scope_visit::{visit, Place};
use crate::{Import, ImportWildcard, Model, Package, PackageMember, PartDef, Visibility};

/// A model in which no two definitions share a name.
pub struct Scoped<'a> {
    pub model: Cow<'a, Model>,
    /// References that can mean several definitions, or none that the package can see. Each says
    /// where it is and what it could mean. They are left as they are, and then name nothing.
    pub ambiguous: Vec<String>,
    /// The definitions that were renamed: full path and new name.
    renamed: BTreeMap<String, String>,
}

/// `model` with a name of its own for every definition; the same model when it is so already.
pub fn unique_names(model: &Model) -> Scoped<'_> {
    let names = Names::new(model);
    let mut copy = model.clone();
    let mut renamed = names.shared();
    let own = names.own_by_name();
    visit(&mut copy, &mut |scope, place, text| {
        if place != Place::Definition && text.contains("::") {
            renamed.extend(names.shadowed_by_unknown(&own, scope, text));
        }
    });
    let renamed = new_names(renamed);
    if renamed.is_empty() {
        return Scoped {
            model: Cow::Borrowed(model),
            ambiguous: Vec::new(),
            renamed,
        };
    }
    let mut ambiguous = Vec::new();
    visit(&mut copy, &mut |scope, place, text| {
        let mut rename = Rename {
            names: &names,
            renamed: &renamed,
            ambiguous: &mut ambiguous,
            scope,
        };
        match place {
            Place::Definition => rename.definition(text),
            Place::Reference => rename.reference(text),
            Place::Expression => *text = map_names(text, |name| rename.new_name(name)),
        }
    });
    ambiguous.sort();
    ambiguous.dedup();
    Scoped {
        model: Cow::Owned(copy),
        ambiguous,
        renamed,
    }
}

/// Writes the full path of each short name that `meanings` explains, in the packages where the
/// rules of SysML do not find that definition and there is another one with the name.
pub(crate) fn write_paths(model: &mut Model, meanings: &Meanings) {
    let copy = model.clone();
    let names = Names::new(&copy);
    let mut by_name: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
    for (path, _) in names.definitions() {
        by_name.entry(last(path)).or_default().push(path);
    }
    let mut unclear = Meanings::new();
    for (package, own) in meanings {
        for (name, path) in own {
            let mut same = by_name.get(name.as_str()).into_iter().flatten();
            let is_found = names.meaning(package, name) == Meaning::Is(path.clone());
            if same.any(|p| *p != path) && !is_found {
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
    visit(model, &mut |scope, place, text| match place {
        Place::Definition => {}
        Place::Reference => {
            let (name, features) = text.split_at(text.find('.').unwrap_or(text.len()));
            if let Some(path) = path_of(scope, name) {
                *text = path + features;
            }
        }
        Place::Expression => *text = map_names(text, |name| path_of(scope, name)),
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
    let text = serde_json::to_string(&report).map(|t| scoped.readable(&t));
    text.and_then(|t| serde_json::from_str(&t))
        .unwrap_or(report)
}

impl Scoped<'_> {
    /// `text` of a report with `Left::Motor` in place of the new name.
    pub fn readable(&self, text: &str) -> String {
        let mut renamed: Vec<_> = self.renamed.iter().collect();
        renamed.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        let mut text = text.to_string();
        for (path, name) in renamed {
            if let Some(scope) = parent(path).filter(|p| !p.is_empty()) {
                text = text.replace(&format!("{scope}::{name}"), path);
            }
            text = text.replace(name, path);
        }
        text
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
            visit(&mut model, &mut |_, place, text| {
                let path = self.readable(text);
                let is_new = path != *text;
                *text = match place {
                    Place::Definition if is_new => last(&path).to_string(),
                    _ => path,
                };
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
    is_package: bool,
    /// In the library of the tool.
    library: bool,
}

/// Every package and definition of a model by full path.
struct Names<'a> {
    all: BTreeMap<String, Namespace<'a>>,
    /// The full path of a definition by the package and short name (`<'R1'>`).
    by_short: BTreeMap<String, String>,
}

/// A name without its quotes.
fn bare(name: &str) -> &str {
    let name = name.trim();
    let inner = name.strip_prefix('\'').and_then(|n| n.strip_suffix('\''));
    inner.unwrap_or(name)
}

/// A qualified name without quotes.
fn unquoted(name: &str) -> String {
    let names: Vec<&str> = segments(name).into_iter().map(bare).collect();
    names.join("::")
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
        self.all.iter().filter(|(_, n)| !n.is_package)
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
        PackageMember::RequirementDef(d) => (&d.name, d.short_name.as_deref()),
        PackageMember::RequirementUsage(d) => (&d.name, d.short_name.as_deref()),
        PackageMember::VerificationDef(d) => (&d.name, None),
        PackageMember::CalcDef(d) | PackageMember::CalcUsage(d) => {
            (&d.name, d.short_name.as_deref())
        }
        PackageMember::AnalysisDef(d) => (&d.name, None),
        PackageMember::MetadataDef(d) => (&d.name, None),
        PackageMember::FlowDef(d) => (&d.name, None),
        PackageMember::PartDef(_)
        | PackageMember::Package(_)
        | PackageMember::PartUsage(_)
        | PackageMember::AnalysisUsage(_)
        | PackageMember::AttributeUsage(_)
        | PackageMember::ViewUsage(_)
        | PackageMember::Satisfy(_)
        | PackageMember::FlowUsage(_)
        | PackageMember::Allocation(_) => return None,
    })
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

    /// `text` is a name, or a path of features that begins with one: `Left::Car.motor`.
    fn reference(&mut self, text: &mut String) {
        let end = text.find('.').unwrap_or(text.len());
        if let Some(name) = self.new_name(&text[..end]) {
            text.replace_range(..end, &name);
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

/// The expression `text` with `f` applied to each name of a definition in it: a qualified name, or
/// the name of a call. Texts, units and features (`motor.mass`) stay.
fn map_names(text: &str, mut f: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '"' => closing(rest, '"'),
            '[' => closing(rest, ']'),
            '0'..='9' => word(rest),
            _ if c == '\'' || c == '_' || c.is_alphabetic() => qualified(rest),
            _ => c.len_utf8(),
        };
        let (token, after) = rest.split_at(len);
        let is_name = c == '\'' || c == '_' || c.is_alphabetic();
        let feature = out.trim_end().ends_with('.');
        let called = after.trim_start().starts_with('(');
        let named = is_name && !feature && (called || segments(token).len() > 1);
        match named.then(|| f(token)).flatten() {
            Some(new) => out.push_str(&new),
            None => out.push_str(token),
        }
        rest = after;
    }
    out
}

/// The length of the text up to and with the next `end`.
fn closing(text: &str, end: char) -> usize {
    text[1..].find(end).map_or(text.len(), |i| i + 2)
}

fn word(text: &str) -> usize {
    let part = |c: char| c == '_' || c.is_alphanumeric();
    text.find(|c| !part(c)).unwrap_or(text.len())
}

/// The length of the qualified name at the start of `text`.
fn qualified(text: &str) -> usize {
    let mut end = 0;
    loop {
        end += match text[end..].starts_with('\'') {
            true => closing(&text[end..], '\''),
            false => word(&text[end..]),
        };
        let more = text[end..].strip_prefix("::");
        let name = |c: char| c == '\'' || c == '_' || c.is_alphabetic();
        if !more.is_some_and(|m| m.starts_with(name)) {
            return end;
        }
        end += 2;
    }
}
