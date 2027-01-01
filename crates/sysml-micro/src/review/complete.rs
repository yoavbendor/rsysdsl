//! The requirements as a whole model: with the items that they name, abstract and `TBD`.
//!
//! What is added for the check stands on lines that are there already, so that a line in what the
//! check finds is a line of the source.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::{last, owner_and_name};

use super::compare::is_other_quantity;
use super::reqs::{Kind, Named, Quantity, Requirement, Requirements};
use crate::ast::MicroScript;
use crate::diag::MicroDiagnostic;
use crate::lexer::{Tok, Token};
use crate::source_map::DefSpan;

pub(crate) struct Complete {
    /// For people.
    pub model: String,
    pub for_check: String,
    edits: Vec<Edit>,
    added: BTreeSet<String>,
}

/// `old` characters at `line` and `col` give way to `new`.
struct Edit {
    line: usize,
    col: usize,
    old: usize,
    new: String,
    /// The same with lines of its own.
    pretty: String,
}

pub(crate) fn complete(source: &str, script: &MicroScript, reqs: &Requirements) -> Complete {
    let tokens = &script.source.tokens;
    let mut edits = Vec::new();
    for r in &reqs.all {
        let starts = |d: &&DefSpan| d.path == r.path && tokens[d.start].line == r.line;
        if let Some(span) = script.source.defs.iter().find(starts) {
            edits.extend(in_requirement(reqs, r, &tokens[span.start..span.end]));
        }
    }
    let NewItems {
        by_package,
        imports,
    } = new_items(reqs);
    let package = |path: &str| {
        let span = script.source.defs.iter().rev().find(|d| d.path == *path);
        span.map(|d| &tokens[d.start..d.end])
    };
    for (path, home) in &imports {
        let mut all = package(path).into_iter().flatten();
        if let Some(open) = all.find(|t| t.kind == Tok::Sym('{')) {
            edits.push(Edit {
                line: open.line,
                col: open.col_end,
                old: 0,
                new: format!(" import {home}::*;"),
                pretty: format!("\n  import {home}::*;"),
            });
        }
    }
    for (path, items) in &by_package {
        if let Some(end) = package(path).and_then(<[Token]>::last) {
            edits.push(Edit {
                line: end.line,
                col: end.col_start,
                old: 0,
                new: items.concat().replace('\n', " "),
                pretty: items.concat(),
            });
        }
    }
    edits.sort_by_key(|e| (e.line, e.col));
    Complete {
        model: apply(source, &edits, |e| &e.pretty),
        for_check: apply(source, &edits, |e| &e.new),
        added: by_package
            .values()
            .flatten()
            .filter_map(|i| name_of(i))
            .collect(),
        edits,
    }
}

/// Values of items become attributes of the requirement: that is how a model says it.
fn in_requirement(reqs: &Requirements, r: &Requirement, tokens: &[Token]) -> Vec<Edit> {
    let is_open = |t: &Token| t.kind == Tok::Sym('{');
    let Some(open) = tokens.iter().position(is_open) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut names: BTreeMap<String, &Kind> = BTreeMap::new();
    let mut at = open + 1;
    while at < tokens.len() {
        if is_word(&tokens[at], "exposes") && !is_declared(&tokens[at - 1]) {
            at += exposed_len(&tokens[at..]);
            continue;
        }
        let path = dotted(&tokens[at..]);
        let len = (path.len() * 2).max(2) - 1;
        let is_used = !path.is_empty() && !is_declared(&tokens[at - 1]);
        if let (true, Named::Of(q)) = (is_used, named(reqs, r, &path)) {
            let of_actor = r.actor(&path[0]).is_some() && is_there(reqs, &q);
            let can_stay = of_actor || can_stay(reqs, r, &q);
            let kind = r.quantities.get(&q).filter(|_| !can_stay);
            if let Some(kind) = kind {
                let (first, end) = (&tokens[at], &tokens[at + len - 1]);
                let name = local_name(r, &q);
                if path.len() > 1 && first.line == end.line {
                    out.push(Edit {
                        line: first.line,
                        col: first.col_start,
                        old: end.col_end - first.col_start,
                        new: name.clone(),
                        pretty: name.clone(),
                    });
                }
                if !r.decl.attrs.iter().any(|a| a.name == name) {
                    names.insert(name, kind);
                }
            }
        }
        at += len;
    }
    let attrs = names.iter().map(|(name, kind)| attr(name, kind, None));
    let attrs: Vec<_> = attrs.collect();
    if !attrs.is_empty() {
        let brace = &tokens[open];
        let has_line = tokens.get(open + 1).is_some_and(|t| t.line > brace.line);
        let more = if has_line { "" } else { "\n   " };
        let lines: String = attrs.iter().map(|a| format!("\n    {a}")).collect();
        out.push(Edit {
            line: brace.line,
            col: brace.col_end,
            old: 0,
            new: attrs.iter().map(|a| format!(" {a}")).collect(),
            pretty: lines + more,
        });
    }
    out
}

fn is_word(token: &Token, word: &str) -> bool {
    matches!(&token.kind, Tok::Ident(w) if w == word)
}

/// How many tokens `exposes a, Battery.mass` has.
fn exposed_len(tokens: &[Token]) -> usize {
    let mut len = 1;
    loop {
        len += (dotted(&tokens[len..]).len() * 2).max(1) - 1;
        match tokens.get(len) {
            Some(t) if t.kind == Tok::Sym(',') => len += 1,
            _ => return len,
        }
    }
}

/// Whether the model has `q`, or gets it here.
fn is_there(reqs: &Requirements, q: &Quantity) -> bool {
    !reqs.is_modelled(&q.item) || reqs.declared_value(q).is_some()
}

/// Whether a condition can name `q` as it is: a value that the subject of `r` has.
fn can_stay(reqs: &Requirements, r: &Requirement, q: &Quantity) -> bool {
    let is_there = is_there(reqs, q);
    let is_plain = !q.name.contains('.') && !is_other_quantity(reqs, r, q);
    r.decl.subject.as_deref().map(last) == Some(&q.item) && is_there && is_plain
}

fn named<'r>(reqs: &Requirements, r: &'r Requirement, path: &[String]) -> Named<'r> {
    match path {
        [] => Named::Nothing,
        path => reqs.named(r, path),
    }
}

/// `Battery.mass` at the start of `tokens`.
fn dotted(tokens: &[Token]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = tokens;
    while let [Token {
        kind: Tok::Ident(name),
        ..
    }, more @ ..] = rest
    {
        out.push(name.clone());
        match more {
            [Token {
                kind: Tok::Sym('.'),
                ..
            }, next @ ..]
                if !dotted(next).is_empty() =>
            {
                rest = next
            }
            _ => break,
        }
    }
    out
}

fn is_declared(before: &Token) -> bool {
    matches!(&before.kind, Tok::Ident(word) if word == "attr") || before.kind == Tok::Sym('@')
}

fn local_name(r: &Requirement, q: &Quantity) -> String {
    let name = q.name.replace('.', "_");
    let bound = r.bound.iter().find(|(_, of)| *of == q);
    match bound {
        Some((name, _)) => name.clone(),
        None if r.decl.subject.as_deref().map(last) == Some(&q.item) => name,
        None => format!("{}_{name}", q.item),
    }
}

/// A value that is not known yet; in a requirement it is written as 0 until a design gives it.
fn attr(name: &str, kind: &Kind, reason: Option<&str>) -> String {
    let tbd = reason.map(|r| format!("TBD(\"{r}\")"));
    let or = |start: &str| tbd.clone().unwrap_or(start.to_string());
    match kind {
        Kind::Unit(unit) => format!("attr {name} = {} [{unit}];", or("0.0")),
        Kind::Unsure => format!(
            "attr {name} = {} [TBD(\"no requirement says its unit\")];",
            or("0.0")
        ),
        Kind::Truth => format!("attr {name} : Boolean = {};", or("false")),
        Kind::Choice(of) if of == "String" => format!("attr {name} : String = {};", or("\"\"")),
        Kind::Choice(of) => match tbd {
            Some(tbd) => format!("attr {name} : {of} = {tbd};"),
            None => format!("attr {name} : {of};"),
        },
    }
}

/// What nothing models.
#[derive(Default)]
struct NewItems {
    /// The text of each item, in the package that it gets.
    by_package: BTreeMap<String, Vec<String>>,
    /// A package that names items of another one, and that one.
    imports: BTreeSet<(String, String)>,
}

/// The innermost package that `paths` are all in; the first of them if there is none.
fn shared_package<'p>(paths: &[&'p str]) -> &'p str {
    let first = paths.first().copied().unwrap_or_default();
    let owner = |path: &&'p str| owner_and_name(path).map(|(owner, _)| owner);
    std::iter::successors(Some(first), owner)
        .find(|home| paths.iter().all(|path| is_inside(path, home)))
        .unwrap_or(first)
}

fn is_inside(path: &str, package: &str) -> bool {
    let rest = path.strip_prefix(package);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

fn new_items(reqs: &Requirements) -> NewItems {
    let mut out = NewItems::default();
    let mut seen = BTreeSet::new();
    let exposed: Vec<_> = reqs.all.iter().flat_map(|r| reqs.exposed(r)).collect();
    for r in reqs.all.iter().chain(&reqs.concerns) {
        let named = r.items.iter().chain(r.people());
        for item in named.filter(|i| !reqs.is_modelled(i)) {
            let is_free = is_name(item) && reqs.named_like(item).is_none();
            if !is_free || !seen.insert(item) {
                continue;
            }
            let by = |r: &&Requirement| r.items.contains(item) || r.people().any(|p| p == item);
            let all = reqs.all.iter().chain(&reqs.concerns);
            let all: Vec<_> = all.filter(by).collect();
            let labels: Vec<_> = all.iter().map(|r| r.label()).collect();
            let mut values: NewValues = BTreeMap::new();
            for r in &reqs.all {
                for (q, kind) in r.quantities.iter().filter(|(q, _)| q.item == *item) {
                    let out = if exposed.contains(q) { "out " } else { "" };
                    let name = (q.name.replace('.', "_"), out);
                    let known = values.entry(name).or_insert((kind, Vec::new()));
                    if *known.0 == Kind::Unsure {
                        known.0 = kind;
                    }
                    known.1.push(r.label());
                }
            }
            let paths = all.iter().filter_map(|r| owner_and_name(&r.path));
            let paths: Vec<_> = paths.map(|(package, _)| package).collect();
            let home = shared_package(&paths);
            let others = paths.iter().filter(|path| !is_inside(path, home));
            out.imports
                .extend(others.map(|path| (path.to_string(), home.to_string())));
            let text = new_item(item, &labels.join(", "), &values);
            out.by_package
                .entry(home.to_string())
                .or_default()
                .push(text);
        }
    }
    out
}

/// By name, and `out ` if it is exposed: the kind, and the requirements that name it.
type NewValues<'a> = BTreeMap<(String, &'a str), (&'a Kind, Vec<&'a str>)>;

fn new_item(item: &str, labels: &str, values: &NewValues) -> String {
    let attrs = values.iter().map(|((name, out), (kind, by))| {
        format!(
            "\n    {out}{}",
            attr(name, kind, Some(&format!("limited by {}", by.join(", "))))
        )
    });
    let attrs: String = attrs.collect();
    format!(
        "\n  abstract part {item} @tbd(\"named by {labels}, not designed yet\") {{{attrs}\n  }}\n"
    )
}

/// The item that [`new_item`] wrote.
fn name_of(text: &str) -> Option<String> {
    let rest = text.trim_start().strip_prefix("abstract part ")?;
    rest.split(' ').next().map(str::to_string)
}

fn is_name(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn apply(source: &str, edits: &[Edit], text: impl Fn(&Edit) -> &String) -> String {
    let mut out = String::with_capacity(source.len() * 2);
    for (i, line) in source.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut chars = line.chars();
        let mut col = 1;
        for e in edits.iter().filter(|e| e.line == i + 1) {
            out.extend(chars.by_ref().take(e.col - col));
            out.push_str(text(e));
            chars.by_ref().take(e.old).for_each(drop);
            col = e.col + e.old;
        }
        out.extend(chars);
    }
    out
}

impl Complete {
    /// Whether `d` is about something that the user wrote.
    pub fn is_of_the_source(&self, d: &MicroDiagnostic) -> bool {
        let mut names = d.element.split("::");
        !names.any(|n| self.added.contains(n))
    }

    /// `d` with the columns of the source.
    pub fn in_the_source(&self, mut d: MicroDiagnostic) -> MicroDiagnostic {
        let Some(line) = d.line else { return d };
        let here = |col: usize| {
            let (col, mut shift) = (col as isize, 0);
            for e in self.edits.iter().filter(|e| e.line == line) {
                let (new, old) = (e.new.chars().count() as isize, e.old as isize);
                // Where `e` begins in the text that was checked.
                let at = e.col as isize + shift;
                if col <= at {
                    break;
                }
                if col < at + new {
                    return e.col + e.old;
                }
                shift += new - old;
            }
            (col - shift).max(1) as usize
        };
        d.col_start = d.col_start.map(here);
        d.col_end = d.col_end.map(here);
        d
    }
}
