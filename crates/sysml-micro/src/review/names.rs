//! What the requirements are about: items that are named, or not, or in two spellings.

use std::collections::BTreeMap;

use super::limits::placeholders;
use super::reqs::Requirements;
use super::{warning, Finding};

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        if r.items.is_empty() {
            out.push(about_nothing(reqs, at));
        } else if let [unknown, ..] = &r.of_nothing[..] {
            let problem = format!("`{unknown}` is a value of no item");
            let fix = "write whose value it is: `Item.value`";
            out.push(warning(reqs, at, "req_value_of_nothing", problem, fix));
        }
        for name in placeholders(reqs, r) {
            let subject = r.items.first().map_or("Item", String::as_str);
            let problem =
                format!("`{name}` stands for a value of the design, and nothing says which one");
            let fix = format!("name what is measured, `require {subject}.temperature <= limit`, or give `{name}` a value in the `bind` of a `satisfy`");
            out.push(warning(reqs, at, "req_measures_nothing", problem, &fix));
        }
        // What `exposes` names is checked in every model.
        let exposed = reqs.exposed(r);
        for q in r.quantities.keys().filter(|q| !exposed.contains(q)) {
            if let Some(part) = reqs.parts.get(q.item.as_str()) {
                let is_there = q.name.contains('(') || reqs.declared_value(q).is_some();
                if !is_there {
                    let problem = format!("`{}` is modelled and has no `{}`", part.name, q.name);
                    let fix = format!(
                        "add `attr {}` to `{}`, or correct the name",
                        q.name, part.name
                    );
                    out.push(warning(reqs, at, "req_value_not_modelled", problem, &fix));
                }
            }
        }
    }
    out.extend(alike(reqs));
    out.extend(same_name(reqs));
    out
}

/// A requirement that is called as the item that it, or another, is about.
fn same_name(reqs: &Requirements) -> Vec<Finding> {
    let is_named = |name: &String| reqs.all.iter().any(|r| r.items.contains(name));
    let all = reqs.all.iter().enumerate();
    let same = all.filter(|(_, r)| is_named(&r.decl.name) && !reqs.is_modelled(&r.decl.name));
    same.map(|(at, r)| {
        let name = &r.decl.name;
        let problem = format!("`{name}` is the name of a requirement and of an item");
        let fix = format!("give the requirement another name: `req {name}Limit`");
        warning(reqs, at, "req_named_as_item", problem, &fix)
    })
    .collect()
}

fn about_nothing(reqs: &Requirements, at: usize) -> Finding {
    let r = &reqs.all[at];
    let problem = format!(
        "`{}` is about no item, so nothing can be traced to it",
        r.label()
    );
    let text = r.text();
    let known = reqs.all.iter().flat_map(|r| &r.items);
    let mut known = known.map(String::as_str).chain(reqs.parts.keys().copied());
    let words: Vec<_> = text.split(|c: char| !c.is_alphanumeric()).collect();
    let mentioned = known.find(|item| words.iter().any(|w| w.eq_ignore_ascii_case(item)));
    let named = mentioned.or_else(|| name_in(&text));
    let fix = match named {
        Some(item) => format!(
            "its text speaks of `{item}`: write `req {} ... on {item}`",
            r.decl.name
        ),
        None => "say which item it is about: `req Name \"ID\" on Item { ... }`".to_string(),
    };
    warning(reqs, at, "req_about_nothing", problem, &fix)
}

/// A name in the middle of a sentence: `the Pump stops`.
fn name_in(text: &str) -> Option<&str> {
    // What stands before a quotation is the source: `Source: Contract, section 3: "..."`.
    let said = text.split_once('"').map_or(text, |(_, said)| said);
    let pairs = said.split(' ').zip(said.split(' ').skip(1));
    let inside = pairs.filter(|(before, _)| before.ends_with(|c: char| c.is_alphanumeric()));
    let mut words = inside.map(|(_, word)| word.trim_matches(|c: char| !c.is_alphanumeric()));
    words.find(|w| {
        let mut letters = w.chars();
        let is_capital = letters.next().is_some_and(char::is_uppercase);
        is_capital && w.len() > 2 && letters.all(char::is_lowercase)
    })
}

/// Two items that are perhaps one, spelled in two ways.
fn alike(reqs: &Requirements) -> Vec<Finding> {
    let mut first: BTreeMap<&str, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        for item in &r.items {
            if first.contains_key(item.as_str()) {
                continue;
            }
            let known = first.iter().find(|(name, _)| is_alike(name, item));
            if let Some((name, before)) = known {
                let place = reqs.place(*before);
                let problem = format!(
                    "`{item}` is perhaps `{name}` of `{}`, line {}: now they are two items",
                    place.label, place.line
                );
                let fix = format!("write `{name}` in both, or give them names that differ more");
                let mut f = warning(reqs, at, "req_items_alike", problem, &fix);
                f.with = vec![place];
                out.push(f);
            }
            first.insert(item, at);
        }
    }
    out
}

fn is_alike(a: &str, b: &str) -> bool {
    let plain = |s: &str| -> Vec<char> {
        let letters = s.chars().filter(|c| *c != '_');
        letters.map(|c| c.to_ascii_lowercase()).collect()
    };
    let is_mark = |c: char| c.is_numeric() || c.is_uppercase();
    // `Sensor1` and `Sensor2`, `ValveA` and `ValveB` are two on purpose.
    let ends = (a.chars().last(), b.chars().last());
    if matches!(ends, (Some(x), Some(y)) if x != y && (is_mark(x) || is_mark(y))) {
        return false;
    }
    let digits = |s: &str| -> String { s.chars().filter(char::is_ascii_digit).collect() };
    if digits(a) != digits(b) {
        return false;
    }
    let (a, b) = (plain(a), plain(b));
    a == b || a.len().min(b.len()) >= 5 && distance_is_one(&a, &b)
}

/// One letter was forgotten, added or replaced, or two were exchanged.
fn distance_is_one(a: &[char], b: &[char]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let same = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    let (short, long) = (&short[same..], &long[same..]);
    match long.len() - short.len() {
        0 => {
            let is_exchange = short.len() > 1
                && (short[0], short[1]) == (long[1], long[0])
                && short[2..] == long[2..];
            !short.is_empty() && short[1..] == long[1..] || is_exchange
        }
        1 => *short == long[1..],
        _ => false,
    }
}
