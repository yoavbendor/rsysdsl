//! What the text of a requirement says that no test can decide, or that another says too.

use super::levels::Levels;
use super::reqs::Requirements;
use super::{warning, Finding};

/// Words that everybody reads in another way.
const VAGUE: [&str; 36] = [
    "adequate",
    "adequately",
    "appropriate",
    "approximately",
    "asap",
    "better",
    "comfortable",
    "convenient",
    "easily",
    "easy",
    "efficient",
    "efficiently",
    "fast",
    "flexible",
    "gracefully",
    "intuitive",
    "light",
    "lightweight",
    "low",
    "maximal",
    "maximize",
    "minimal",
    "minimize",
    "normal",
    "optimal",
    "quick",
    "quickly",
    "quiet",
    "reasonable",
    "reliable",
    "robust",
    "safe",
    "sufficient",
    "sufficiently",
    "suitable",
    "typical",
];

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let levels = Levels::of(reqs);
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        if r.decl.strength.as_deref() == Some("info") {
            continue;
        }
        if r.decl.id.is_none() {
            let problem = format!(
                "`{}` has no ID, so no test and no design can refer to it",
                r.decl.name
            );
            let fix = format!(
                "write `req {} \"SYS-001\"`, with an ID of its own",
                r.decl.name
            );
            out.push(warning(reqs, at, "req_without_id", problem, &fix));
        }
        if r.decl.doc.is_none() && r.decl.rationale.is_none() {
            let problem = format!("`{}` does not say where it comes from", r.label());
            let fix = "write its source above it: `/// Source: contract, section 3: \"...\"`";
            out.push(warning(reqs, at, "req_without_source", problem, fix));
        }
        // What one of the lower ones can be tested for is enough for the higher one.
        let is_split = levels.below(at).any(|b| reqs.all[b].is_testable());
        if !r.is_testable() && r.decl.tbd.is_none() && !is_split {
            out.push(untestable(reqs, at));
        }
    }
    out.extend(copied(reqs, &levels));
    out
}

fn untestable(reqs: &Requirements, at: usize) -> Finding {
    let r = &reqs.all[at];
    let words = words_of(&r.text());
    let vague = words.iter().find(|w| VAGUE.contains(&w.as_str()));
    let item = r.items.first().map_or("Item", String::as_str);
    let problem = match vague {
        Some(word) => format!("`{}` cannot be tested: how much is \"{word}\"?", r.label()),
        None => format!("`{}` cannot be tested: it has no `require`", r.label()),
    };
    let measure = match vague.map(String::as_str) {
        Some("asap" | "fast" | "quick" | "quickly") => "time <= 2.0 [s]",
        Some("light" | "lightweight") => "mass <= 5.0 [kg]",
        _ => "value <= limit",
    };
    let fix = format!("say what is measured and its limit, `require {item}.{measure}`, or mark it as open: `on {item} @tbd(\"why\")`");
    warning(reqs, at, "req_not_testable", problem, &fix)
}

/// The words that say something, without where they come from.
fn words_of(text: &str) -> Vec<String> {
    let quoted: Vec<_> = text.split('"').skip(1).step_by(2).collect();
    let is_source = text.trim_start().to_lowercase().starts_with("source");
    let said = match (quoted.is_empty(), is_source) {
        (false, true) => quoted.join(" "),
        (true, true) => return Vec::new(),
        _ => text.to_string(),
    };
    let words = said.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The same sentence about the same item.
fn copied(reqs: &Requirements, levels: &Levels) -> Vec<Finding> {
    let texts: Vec<_> = reqs.all.iter().map(|r| words_of(&r.text())).collect();
    let mut out = Vec::new();
    for (at, r) in reqs
        .all
        .iter()
        .enumerate()
        .filter(|(at, _)| texts[*at].len() >= 4)
    {
        // Two that are computed are compared by what they demand.
        let is_same = |other: &usize| {
            let o = &reqs.all[*other];
            texts[*other] == texts[at]
                && !levels.are_related(*other, at)
                && o.items == r.items
                && !(o.is_testable() && r.is_testable())
        };
        if let Some(other) = (0..at).find(is_same) {
            let place = reqs.place(other);
            let problem = format!(
                "`{}` has the same text as `{}` in line {}",
                r.label(),
                place.label,
                place.line
            );
            let fix = "remove one of the two, or change what this copy should say";
            let mut f = warning(reqs, at, "req_copy", problem, fix);
            f.with = vec![place];
            out.push(f);
        }
    }
    out
}
