//! A name is declared once: a second declaration would take the place of the first.

use std::collections::BTreeSet;

use sysml_core::units::{check_unit, UnitCheck};

use crate::ast::{
    ActionLine, AttrDecl, CalcDecl, ConnectDecl, InterfaceDecl, MicroScript, PartDecl, PkgItem,
    PkgMode, PkgStmt, PortDecl, ReqDecl, ScriptItem, StateDecl,
};
use crate::check_types::is_users;
use crate::diag::MicroDiagnostic;
use crate::lexer::{Tok, Token};
use crate::lower::new_package;
use crate::source_map::SourceMap;

/// What `script` declares twice. A patch that declares anew what an earlier statement declared is
/// how a definition is changed, so only one statement at a time is looked at.
pub(crate) fn check_names(script: &MicroScript) -> Vec<MicroDiagnostic> {
    let mut out = Vec::new();
    let mut packages = BTreeSet::new();
    for ScriptItem::Pkg(pkg) in &script.items {
        if pkg.mode == PkgMode::Declare && !packages.insert(&pkg.name) {
            out.push(twice_defined(&pkg.name, &pkg.name, pkg.line));
        }
        if !is_users(&new_package(pkg, false)) {
            out.push(name_of_the_tool(pkg));
        }
        check_package(pkg, &pkg.name, &script.source, &mut out);
    }
    out
}

fn check_package(pkg: &PkgStmt, path: &str, source: &SourceMap, out: &mut Vec<MicroDiagnostic>) {
    let mut names = BTreeSet::new();
    let tokens = tokens_of(pkg, source);
    for (item, line) in pkg.items.iter().zip(&pkg.item_lines) {
        if let PkgItem::Remove(r) = item {
            if r.member.is_none() {
                names.remove(r.target_def.as_str());
            }
        }
        let Some(name) = item.name() else { continue };
        let element = format!("{path}::{name}");
        if !names.insert(name) {
            out.push(twice_defined(&element, name, *line));
        }
        if let Some(used) = used_as_unit(name, tokens) {
            out.push(hides_a_unit(&element, name, used, *line));
        }
        if let PkgItem::SubPkg(sub) = item {
            check_package(sub, &element, source, out);
        }
        for line_twice in repeated(item) {
            out.push(written_twice(&element, &line_twice));
        }
        for (kind, members) in members(item) {
            check_members(&element, kind, &members, *line, source, out);
        }
    }
}

/// What `pkg` has between its braces.
fn tokens_of<'s>(pkg: &PkgStmt, source: &'s SourceMap) -> &'s [Token] {
    let tokens = &source.tokens;
    let is_word = |t: &Token, word: &str| matches!(&t.kind, Tok::Ident(w) if w == word);
    let starts =
        |t: &[Token]| t[0].line == pkg.line && is_word(&t[0], "pkg") && is_word(&t[1], &pkg.name);
    let Some(start) = tokens.windows(2).position(starts) else {
        return &[];
    };
    let mut depth = 0;
    let is_end = |t: &Token| {
        match t.kind {
            Tok::Sym('{') => depth += 1,
            Tok::Sym('}') => depth -= 1,
            _ => return false,
        }
        depth == 0
    };
    let len = tokens[start..].iter().position(is_end);
    &tokens[start..len.map_or(tokens.len(), |len| start + len)]
}

/// The line of a number, `9.0 [V]` or `9.0 [V/s]`, whose unit has the word `name` in it. The unit
/// of an open value is only a text in SysML.
fn used_as_unit(name: &str, tokens: &[Token]) -> Option<usize> {
    if !matches!(check_unit(name), UnitCheck::Ok(_)) {
        return None;
    }
    let has_it = |pair: &&[Token]| match (&pair[0].kind, &pair[1].kind) {
        (Tok::Num(_), Tok::Bracket(unit)) => {
            let mut words = unit.split(|c: char| !(c.is_alphanumeric() || c == '_'));
            words.any(|word| word == name)
        }
        _ => false,
    };
    tokens.windows(2).find(has_it).map(|pair| pair[1].line)
}

/// In SysML the nearest name counts: next to a `part V`, `[V]` is this part and no volt.
fn hides_a_unit(element: &str, name: &str, used: usize, line: usize) -> MicroDiagnostic {
    let problem = format!("`{name}` is also the unit in line {used}, which would then mean this");
    let fix = format!("give it another name, of more than a letter: `{name}Check`");
    let mut d = MicroDiagnostic::error("hides_a_unit", element, problem, fix);
    d.line = Some(line);
    d
}

fn name_of_the_tool(pkg: &PkgStmt) -> MicroDiagnostic {
    let name = &pkg.name;
    let mut d = MicroDiagnostic::error(
        "reserved_package_name",
        name,
        format!("`{name}` is a name for packages that come with the tool, which are not checked"),
        "give the package another name",
    );
    d.line = Some(pkg.line);
    d
}

fn twice_defined(element: &str, name: &str, line: usize) -> MicroDiagnostic {
    let mut d = MicroDiagnostic::error(
        "duplicate_definition",
        element,
        format!("`{name}` is defined twice, and only one of them would be in the model"),
        "give one of them another name; to change a definition, use `in pkg` or `upsert pkg`",
    );
    d.line = Some(line);
    d
}

fn written_twice(element: &str, what: &str) -> MicroDiagnostic {
    MicroDiagnostic::error(
        "written_twice",
        element,
        format!("`{what}` is written twice"),
        "remove one of them, or change what the copy should say",
    )
}

fn repeated_in_requirement(d: &ReqDecl, out: &mut Vec<String>) {
    twice(&d.requires, |r| format!("require {r}"), out);
    twice(&d.logic_lines, |l| format!("logic {l}"), out);
    twice(&d.exposes, |p| format!("exposes {}", p.join(".")), out);
    twice(&d.refines, |r| format!("refines {r}"), out);
    twice(&d.concerns, |c| format!("concern {c}"), out);
}

/// The lines of `item` that say again what one before them says: often a copy that was not changed.
fn repeated(item: &PkgItem) -> Vec<String> {
    let mut out = Vec::new();
    match item {
        PkgItem::Part(d) => {
            let connect = |c: &ConnectDecl| format!("connect {} -> {}", c.from, c.to);
            twice(&d.connects, connect, &mut out);
            twice(
                &d.fmea,
                |f| format!("@fmea(mode: {})", f.failure_mode),
                &mut out,
            );
            twice(&d.exhibits, |s| format!("exhibit {s}"), &mut out);
            twice(&d.performs, |a| format!("perform {a}"), &mut out);
            twice(&d.satisfies, |s| format!("satisfy {}", s.req), &mut out);
            twice(
                &d.not_satisfied,
                |s| format!("not satisfy {}", s.req),
                &mut out,
            );
            twice(
                &d.allocates,
                |(f, t)| format!("allocate {f} -> {t}"),
                &mut out,
            );
            twice(
                &d.independent,
                |(a, b)| format!("@independent({a}, {b})"),
                &mut out,
            );
            twice(
                &d.asil_decomps,
                |a| format!("@asil_decompose(goal: {})", a.goal),
                &mut out,
            );
        }
        PkgItem::Req(d) => repeated_in_requirement(d, &mut out),
        PkgItem::State(d) => {
            twice(
                &d.transitions,
                |t| format!("from {} -> {}", t.from, t.to),
                &mut out,
            );
        }
        PkgItem::Action(d) => {
            // `h.power = 1.0` can stand again after something else.
            for pair in d.lines.windows(2) {
                if let [ActionLine::Assign { target, value }, again] = pair {
                    let is_again = pair[0] == *again;
                    out.extend(is_again.then(|| format!("{target} = {value}")));
                }
            }
        }
        _ => {}
    }
    out
}

fn twice<T: PartialEq>(all: &[T], say: impl Fn(&T) -> String, out: &mut Vec<String>) {
    let is_again = |(i, one): &(usize, &T)| all[..*i].contains(one);
    let again = all.iter().enumerate().filter(is_again);
    out.extend(again.map(|(_, one)| say(one)));
}

fn check_members(
    element: &str,
    kind: &str,
    members: &[&str],
    line: usize,
    source: &SourceMap,
    out: &mut Vec<MicroDiagnostic>,
) {
    let mut seen = BTreeSet::new();
    for name in members {
        if seen.insert(name) {
            continue;
        }
        let mut d = MicroDiagnostic::error(
            "duplicate_member",
            format!("{element}::{name}"),
            format!("`{element}` declares the {kind} `{name}` twice"),
            "remove one of them or give it another name",
        );
        d.line = source.second_declaration(element, line, name);
        out.push(d);
    }
}

/// The names that `item` declares inside itself, by what must not share a name.
fn members(item: &PkgItem) -> Vec<(&'static str, Vec<&str>)> {
    match item {
        PkgItem::Part(d) => vec![("member", part_members(d))],
        PkgItem::Req(d) | PkgItem::Concern(d) => {
            let people = d.stakeholders.iter().chain(&d.actors);
            let people = people.map(|(name, _)| name.as_str());
            vec![(
                "name",
                names_of(&d.attrs).into_iter().chain(people).collect(),
            )]
        }
        PkgItem::Item(d) => vec![("attribute", names_of(&d.attrs))],
        PkgItem::Port(PortDecl { items, attrs, .. }) => {
            let items = items.iter().map(|i| i.name.as_str());
            vec![("member", items.chain(names_of(attrs)).collect())]
        }
        PkgItem::Interface(InterfaceDecl { ends, attrs, .. }) => {
            let ends = ends.iter().map(|e| e.name.as_str());
            vec![("member", ends.chain(names_of(attrs)).collect())]
        }
        PkgItem::Calc(CalcDecl { params, locals, .. }) => {
            let all = params.iter().chain(locals);
            vec![("value", all.map(|(name, _)| name.as_str()).collect())]
        }
        PkgItem::State(StateDecl { modes, .. }) => {
            vec![("mode", modes.iter().map(|m| m.name.as_str()).collect())]
        }
        PkgItem::Enum(d) => vec![("variant", d.variants.iter().map(String::as_str).collect())],
        PkgItem::Variation(d) => {
            let variants = d.variants.iter().map(|(name, _)| name.as_str());
            vec![("variant", variants.collect())]
        }
        _ => Vec::new(),
    }
}

fn names_of(attrs: &[AttrDecl]) -> Vec<&str> {
    attrs.iter().map(|a| a.name.as_str()).collect()
}

fn part_members(d: &PartDecl) -> Vec<&str> {
    let mut out = names_of(&d.attrs);
    out.extend(d.parts.iter().map(|p| p.name.as_str()));
    out.extend(d.ports.iter().map(|p| p.name.as_str()));
    out.extend(d.portions.iter().map(|p| p.name.as_str()));
    out.extend(d.connects.iter().filter_map(|c| c.name.as_deref()));
    out
}
