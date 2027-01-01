//! The formulas of a model as SysML writes them. In `.msysml` a guard names a value of the part
//! alone (`temp > 3.0`), a function has no package (`sqrt(x)`), and a value can be named like a
//! word of SysML (`exit`).

use std::collections::{BTreeMap, BTreeSet};

use sysml_core::keywords::is_plain_name;
use sysml_core::units::DimVal;
use sysml_ir::names::{escape_sysml_name, last, quoted_len};
use sysml_ir::{
    ActionUsage, Argument, Direction, Formula, Model, Package, PackageMember, StateDef, TriggerKind,
};

use crate::infer::CalcSigs;
use crate::law_of_part;
use crate::lower::typed_action;
use crate::safety_labels;
use crate::subject;
use crate::units_in_calls;
use crate::wasm_expr::names_in;

/// The name of what comes with an event, as in the models that Rust builds.
const PAYLOAD: &str = "payload";

/// `model` with its formulas in SysML. Everything that writes or reads SysML text takes this one.
pub(crate) fn in_sysml(mut model: Model, calc_units: &CalcSigs) -> Model {
    safety_labels::rename(&mut model);
    units_in_calls::write_conversions(&mut model, calc_units);
    law_of_part::put_on_parts(&mut model, calc_units);
    subject::name_the_subjects(&mut model);
    let mut calcs = BTreeSet::new();
    let mut times = BTreeSet::new();
    let mut subjects = Subjects::new();
    for package in &model.packages {
        subjects_of(package, &mut subjects);
        calcs_of(package, &mut calcs);
        times_of(package, &mut times);
    }
    let own = |p: &&mut Package| !p.comes_with_the_tool();
    for package in model.packages.iter_mut().filter(own) {
        durations(package, &times);
        states(package, &subjects);
        package.for_each_formula(&mut |_, f| {
            let write = |path: &str, is_call| match is_call {
                true if !calcs.contains(last(path)) => function(path),
                _ => quoted(path),
            };
            // `if a then b else c` is `if a ? b else c`.
            *f = Formula::from(tokens_rewritten(f, "?", write));
        });
    }
    model
}

/// The name that each action has for the part it changes.
type Subjects = BTreeMap<String, String>;

fn subjects_of(package: &Package, out: &mut Subjects) {
    for member in &package.members {
        match member {
            PackageMember::Package(inner) => subjects_of(inner, out),
            PackageMember::ActionDef(action) => {
                let subject = action.params.first().and_then(|p| p.known_as());
                out.extend(subject.map(|s| (action.name.clone(), s.to_string())));
            }
            _ => {}
        }
    }
}

fn calcs_of(package: &Package, out: &mut BTreeSet<String>) {
    for member in &package.members {
        match member {
            PackageMember::Package(inner) => calcs_of(inner, out),
            PackageMember::CalcDef(c) => drop(out.insert(c.name.clone())),
            _ => {}
        }
    }
}

/// The names in what the transitions wait for: `after hold from On -> Off`.
fn times_of(package: &Package, out: &mut BTreeSet<String>) {
    for member in &package.members {
        match member {
            PackageMember::Package(inner) => times_of(inner, out),
            PackageMember::StateDef(state) => {
                let timing = state.transitions.iter().filter_map(|t| t.timing.as_ref());
                for time in timing.filter(|t| t.kind == TriggerKind::After) {
                    let mut names = Vec::new();
                    if let Ok(tree) = time.expr.tree() {
                        names_in(tree, &mut names);
                    }
                    out.extend(names.iter().filter_map(|path| path.last().cloned()));
                }
            }
            _ => {}
        }
    }
}

/// SysML waits for a duration and not for a `Real`, so the values named in `times` are such.
fn durations(package: &mut Package, times: &BTreeSet<String>) {
    for member in &mut package.members {
        let attributes = match member {
            PackageMember::Package(inner) => {
                durations(inner, times);
                continue;
            }
            PackageMember::PartDef(part) => &mut part.attributes,
            _ => continue,
        };
        for a in attributes {
            let unit = DimVal::from_unit(a.unit.as_deref().unwrap_or("s"));
            let is_waited_for = a.known_as().is_some_and(|name| times.contains(name));
            if is_waited_for && unit.compatible(DimVal::from_unit("s")) {
                a.type_name = Some("ISQ::DurationValue".into());
            }
        }
    }
}

fn states(package: &mut Package, subjects: &Subjects) {
    for member in &mut package.members {
        match member {
            PackageMember::Package(inner) => states(inner, subjects),
            PackageMember::StateDef(state) => {
                uses_of_actions(state, subjects);
                name_the_owners(state);
            }
            _ => {}
        }
    }
}

/// `entry: TurnOn` is `entry action turnOn : TurnOn { inout heater = target; }`, as in the models that
/// Rust builds: only so does it say which part it changes.
fn uses_of_actions(state: &mut StateDef, subjects: &Subjects) {
    let has_target = state.subject_type.is_some();
    let complete = |action: &mut ActionUsage, used: &mut BTreeSet<String>| {
        let name = name_of_use(action);
        if action.name.is_empty() && used.insert(name.clone()) {
            action.name = name;
        }
        let def = last(action.type_name.as_deref().unwrap_or_default());
        let subject = subjects.get(def).filter(|_| has_target);
        if let (Some(subject), true) = (subject, action.arguments.is_empty()) {
            action.arguments.push(Argument {
                name: subject.clone(),
                value: "target".into(),
                direction: Direction::InOut,
            });
        }
    };
    for mode in &mut state.states {
        let actions = [
            &mut mode.entry_action,
            &mut mode.do_action,
            &mut mode.exit_action,
        ];
        let mut used = BTreeSet::new();
        let actions = actions.into_iter().flatten();
        actions.for_each(|action| complete(action, &mut used));
    }
    for tr in &mut state.transitions {
        // `do action : Heat`: an action definition is performed by an action of its type.
        tr.effect_action = tr
            .effect_action
            .take()
            .or_else(|| typed_action(tr.effect.take()?));
        if let Some(action) = &mut tr.effect_action {
            complete(action, &mut BTreeSet::new());
        }
    }
}

/// In the conditions of `state`: `temp` is `target.temp`, and `event.level` is `payload.level`.
fn name_the_owners(state: &mut StateDef) {
    for tr in &mut state.transitions {
        if tr.trigger.is_some() {
            tr.trigger_payload_name = Some(PAYLOAD.into());
        }
        let timing = tr.timing.iter_mut().map(|t| &mut t.expr);
        for f in timing.chain(&mut tr.guard) {
            *f = Formula::from(rewritten(f, |path, is_call| {
                let (first, rest) = path.split_once('.').unwrap_or((path, ""));
                match first {
                    _ if is_call || path.contains("::") => path.into(),
                    "event" if !rest.is_empty() => format!("{PAYLOAD}.{rest}"),
                    "target" | "subject" if !rest.is_empty() => format!("target.{rest}"),
                    _ => format!("target.{path}"),
                }
            }));
        }
    }
}

/// `turnOn` for a use of `TurnOn`, as in the models that Rust builds.
fn name_of_use(action: &ActionUsage) -> String {
    lower_first(last(action.type_name.as_deref().unwrap_or_default()))
}

pub(crate) fn lower_first(name: &str) -> String {
    let mut rest = name.chars();
    let first = rest.next().map(|c| c.to_ascii_lowercase());
    first.into_iter().chain(rest).collect()
}

fn function(name: &str) -> String {
    match name {
        "sqrt" | "abs" | "floor" | "round" | "min" | "max" => format!("RealFunctions::{name}"),
        "sin" | "cos" | "tan" => format!("TrigFunctions::{name}"),
        "pow" => "RealFunctions::'^'".into(),
        other => quoted(other),
    }
}

/// `heater.exit` is `heater.'exit'`.
fn quoted(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while !rest.is_empty() {
        let len = segment(rest);
        let name = &rest[..len];
        out += &match name.starts_with('\'') || is_plain_name(name) {
            true => name.to_string(),
            false => escape_sysml_name(name),
        };
        rest = &rest[len..];
        let sign = rest.len() - rest.trim_start_matches([':', '.']).len();
        out += &rest[..sign];
        rest = &rest[sign..];
    }
    out
}

/// The length of the first name of a path.
fn segment(path: &str) -> usize {
    quoted_len(path).unwrap_or_else(|| path.find([':', '.']).unwrap_or(path.len()).max(1))
}

/// `formula` with each name replaced by what `write` gives for it; `true` says that it is called.
pub(crate) fn rewritten(formula: &str, write: impl Fn(&str, bool) -> String) -> String {
    tokens_rewritten(formula, "then", write)
}

/// The same, with `then` in the place of that word.
fn tokens_rewritten(formula: &str, then: &str, write: impl Fn(&str, bool) -> String) -> String {
    const WORDS: [&str; 9] = [
        "and", "or", "not", "if", "then", "else", "true", "false", "new",
    ];
    let mut out = String::new();
    let mut rest = formula;
    while let Some(first) = rest.chars().next() {
        let len = match first {
            '"' => rest[1..].find('"').map_or(rest.len(), |end| end + 2),
            '[' => rest.find(']').map_or(rest.len(), |end| end + 1),
            '0'..='9' => number_len(rest),
            _ => path_len(rest),
        };
        let (token, after) = rest.split_at(len.max(first.len_utf8()));
        let is_name = len > 0 && (first == '\'' || first == '_' || first.is_alphabetic());
        out += &match is_name && !WORDS.contains(&token) {
            true => write(token, after.trim_start().starts_with('(')),
            false if token == "then" => then.to_string(),
            false => token.to_string(),
        };
        rest = after;
    }
    out
}

/// `3.5e-2`
fn number_len(text: &str) -> usize {
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let is_sign = matches!(c, '+' | '-') && matches!(before, 'e' | 'E');
        if !(c.is_ascii_alphanumeric() || c == '.' || is_sign) {
            return at;
        }
        before = c;
    }
    text.len()
}

/// `heater.power`, `Plant::'exit'`: 0 if `text` does not start with a name.
fn path_len(text: &str) -> usize {
    let mut len = 0;
    loop {
        let rest = &text[len..];
        let word = rest
            .find(|c: char| c != '_' && !c.is_alphanumeric())
            .unwrap_or(rest.len());
        let name = quoted_len(rest).unwrap_or(word);
        if name == 0 {
            return len;
        }
        len += name;
        let after = &text[len..];
        let sign = if after.starts_with("::") {
            2
        } else {
            usize::from(after.starts_with('.'))
        };
        let next = after[sign..].chars().next();
        let goes_on = next.is_some_and(|c| c == '\'' || c == '_' || c.is_alphabetic());
        if sign == 0 || !goes_on {
            return len;
        }
        len += sign;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_change_and_the_rest_stays() {
        let text = "if a.exit >= 3.5e-2 [m] and not f(x) then P::'on' else \"a b\" + 2.0 * y";
        let new = rewritten(text, |path, is_call| {
            format!("<{path}{}>", if is_call { "!" } else { "" })
        });
        let expected =
            "if <a.exit> >= 3.5e-2 [m] and not <f!>(<x>) then <P::'on'> else \"a b\" + 2.0 * <y>";
        assert_eq!(new, expected);
    }

    #[test]
    fn words_of_sysml_are_quoted() {
        assert_eq!(quoted("a.exit"), "a.'exit'");
        assert_eq!(quoted("P::'on'.flow"), "P::'on'.'flow'");
    }
}
