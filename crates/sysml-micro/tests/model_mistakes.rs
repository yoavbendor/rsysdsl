//! Mistakes of a modeler, planted into right models one at a time: does the check say something?

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::Model;
use sysml_micro::{split_net, MicroReport, MicroSession};

/// How many mistakes of each kind the check lets through. Nearly all give another right model: a part
/// that is called something else, a load of 2 kg that nothing adds up, a line of a trade study less.
/// If a number grows, `cargo test -p sysml-micro --test model_mistakes -- --nocapture` tells which ones
/// are new; if it shrinks, write it here. With `AUDIT_MISTAKES=1` it also tells which of them the slow
/// audit of `rsysdsl check` finds: a requirement that nothing satisfies, a wrong way round `<=`.
const LET_THROUGH: [(&str, usize); 10] = [
    ("left out", 51),
    ("other name", 119),
    ("other sign", 29),
    ("other unit", 54),
    ("row left out", 130),
    ("row twice", 10),
    ("swapped", 14),
    ("typo", 118),
    ("unit of nothing", 21),
    ("all planted", 12843),
];

const MODELS: [(&str, &str); 6] = [
    (
        "cooler",
        include_str!("../../sysml-micro-macro/tests/models/cooler.msysml"),
    ),
    (
        "heaters",
        include_str!("../../sysml-micro-macro/tests/models/heaters.msysml"),
    ),
    ("thermal", include_str!("fixtures/thermal_safety.msysml")),
    ("tools", include_str!("fixtures/power_tools_line.msysml")),
    (
        "ebike",
        include_str!("../../../examples/ebike/06_trade_study.msysml"),
    ),
    ("sdv", include_str!("../../../examples/sdv/sdv.msysml")),
];

/// A piece of the text: a name, a number, a unit in brackets, a string, or a sign.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Name,
    Number,
    Unit,
    Text,
    Sign,
}

fn pieces(src: &str) -> Vec<(Kind, usize, usize)> {
    let (bytes, mut at, mut out) = (src.as_bytes(), 0, Vec::new());
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let run = |from: usize, f: &dyn Fn(u8) -> bool| {
        from + bytes[from..].iter().take_while(|b| f(**b)).count()
    };
    while at < bytes.len() {
        let b = bytes[at];
        let (kind, end) = match b {
            _ if b.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'/' if bytes[at..].starts_with(b"//") => {
                at = run(at, &|b| b != b'\n');
                continue;
            }
            b'"' => (Kind::Text, run(at + 1, &|b| b != b'"') + 1),
            b'[' => (Kind::Unit, run(at, &|b| b != b']') + 1),
            _ if b.is_ascii_digit() => (Kind::Number, run(at, &|b| is_word(b) || b == b'.')),
            _ if is_word(b) => (Kind::Name, run(at, &is_word)),
            _ => {
                let signs = ["->", ":>>", ":>", "<=", ">=", "::", "=>"];
                let long = signs.iter().find(|s| src[at..].starts_with(**s));
                (Kind::Sign, at + long.map_or(1, |s| s.len()))
            }
        };
        out.push((kind, at, end));
        at = end;
    }
    out
}

const SIGNS: [(&str, &str); 14] = [
    ("<=", ">="),
    (">=", "<="),
    ("<", ">"),
    (">", "<"),
    ("+", "-"),
    ("-", "+"),
    ("*", "/"),
    ("/", "*"),
    (":>>", ":>"),
    (":>", ":"),
    (":", ":>"),
    ("->", "="),
    ("=", ":"),
    ("~", "&"),
];

struct Mistake {
    kind: &'static str,
    line: usize,
    what: String,
    text: String,
}

fn mistakes(src: &str) -> Vec<Mistake> {
    let mut out = Vec::new();
    let mut plant = |kind, from: usize, to: usize, new: &str| {
        let line = src[..from].matches('\n').count() + 1;
        let row = src.lines().nth(line - 1).unwrap_or_default().trim();
        let old = src[from..to].trim();
        let what = format!("`{old}` -> `{}` in `{row}`", new.trim());
        if src[from..to] == *new {
            return;
        }
        let text = format!("{}{new}{}", &src[..from], &src[to..]);
        out.push(Mistake {
            kind,
            line,
            what,
            text,
        });
    };
    let pieces = pieces(src);
    let names: BTreeSet<_> = pieces
        .iter()
        .filter(|p| p.0 == Kind::Name)
        .map(|p| &src[p.1..p.2])
        .collect();
    for (i, &(kind, from, to)) in pieces.iter().enumerate() {
        let old = &src[from..to];
        plant("left out", from, to, " ");
        match kind {
            Kind::Name => {
                plant("typo", from, to, &format!("{old}x"));
                let other = names.iter().cycle().skip_while(|n| **n != old);
                let step = 1 + (i * 7) % (names.len() - 1);
                plant("other name", from, to, other.clone().nth(step).unwrap());
            }
            Kind::Unit => {
                for unit in ["[kg]", "[mK]", "[V*s]"] {
                    plant("other unit", from, to, unit);
                }
                plant("unit of nothing", from, to, "[1]");
            }
            Kind::Sign => {
                for (sign, other) in SIGNS {
                    if sign == old {
                        plant("other sign", from, to, other);
                    }
                }
            }
            _ => {}
        }
        if let Some(&(_, next, end)) = pieces.get(i + 1) {
            let swapped = format!("{} {old}", &src[next..end]);
            plant("swapped", from, end, &swapped);
        }
    }
    let mut at = 0;
    for row in src.split_inclusive('\n') {
        let is_whole = row.matches('{').count() == row.matches('}').count();
        if is_whole && !row.trim().is_empty() && !row.trim().starts_with("//") {
            plant("row left out", at, at + row.len(), "\n");
            plant("row twice", at, at + row.len(), &row.repeat(2));
        }
        at += row.len();
    }
    out
}

fn check(src: &str) -> (MicroReport, Model) {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    let model = session.model();
    (report, model)
}

fn said(report: &MicroReport) -> BTreeMap<(String, String), usize> {
    let mut said = BTreeMap::new();
    for d in &report.diagnostics {
        *said.entry((d.code.clone(), d.element.clone())).or_default() += 1;
    }
    said
}

/// Whether to run the slow audit on what the check lets through, to compare the two.
fn audited() -> bool {
    std::env::var_os("AUDIT_MISTAKES").is_some()
}

/// What the check makes of a mistake: refused, warned of, or let through.
fn outcome(m: &Mistake, before: &BTreeMap<(String, String), usize>, model: &Model) -> &'static str {
    let (after, changed) = check(&m.text);
    let is_new = |(k, n): (&(String, String), &usize)| before.get(k) < Some(n);
    if !after.ok {
        return "refused";
    }
    if said(&after).iter().any(is_new) {
        return "warned";
    }
    if audited() && !MicroSession::new().apply_patch(&m.text, true).ok {
        return "left to the audit";
    }
    match changed == *model {
        true => "no effect",
        false => "accepted",
    }
}

/// `f` of each of `all`, on all the cores.
fn on_all_cores<T: Sync, R: Send>(all: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let take = || all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        std::iter::from_fn(take).map(&f).collect::<Vec<_>>()
    };
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..cores).map(|_| s.spawn(work)).collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    })
}

#[test]
fn a_planted_mistake_is_noticed() {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (name, src) in MODELS {
        let src = split_net(src).0;
        let (before, model) = check(&src);
        assert!(before.ok, "{name}: {:#?}", before.diagnostics);
        let before = said(&before);
        let all = mistakes(&src);
        *counts.entry("all planted").or_default() += all.len();
        let mut found = on_all_cores(&all, |m| {
            (m.line, m.kind, outcome(m, &before, &model), m.what.clone())
        });
        found.retain(|(_, _, how, _)| !["refused", "warned"].contains(how));
        found.sort();
        for (line, kind, how, what) in found {
            *counts.entry(kind).or_default() += 1;
            println!("{how}\t{kind}\t{name}:{line}\t{what}");
        }
    }
    assert_eq!(counts, BTreeMap::from(LET_THROUGH));
}
