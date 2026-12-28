//! Compact Horn-clause (Datalog) contradiction solver for `logic_rule`, `logic_fact`, and `logic "..."`.
//!
//! Runs in sub-millisecond time in memory without `rustc` proc-macros.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::MicroDiagnostic;
use crate::lower::LogicEntry;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Term {
    Const(String),
    Var(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Atom {
    pred: String,
    args: Vec<Term>,
}

#[derive(Debug, Clone)]
enum Lit {
    Pos(Atom),
    Neq(Term, Term),
}

#[derive(Debug, Clone)]
enum Head {
    Atom(Atom),
    False,
}

#[derive(Debug, Clone)]
struct Clause {
    entry: LogicEntry,
    body: Vec<Lit>,
    head: Head,
}

/// Check all Horn clauses in `entries` per package for contradictions (`false`).
pub(crate) fn check_logic(entries: &[LogicEntry], diags: &mut Vec<MicroDiagnostic>) {
    let mut by_pkg: BTreeMap<&str, Vec<Clause>> = BTreeMap::new();
    for entry in entries {
        match parse_clause(entry) {
            Ok(clause) => by_pkg.entry(entry.pkg.as_str()).or_default().push(clause),
            Err(msg) => diags.push(MicroDiagnostic::error(
                "bad_logic_syntax",
                format!("{}::{}", entry.pkg, entry.id),
                msg,
                "use Horn clause form: `p(a, b)`, `p(X) && q(X) => r(X)`, or `p(X) && q(X) => false`",
            )),
        }
    }
    for (pkg, clauses) in by_pkg {
        let required: Vec<_> = clauses
            .iter()
            .filter(|c| c.entry.strength == "required")
            .cloned()
            .collect();
        if let Some(core) = find_minimal_contradiction(&required) {
            let summary = core
                .iter()
                .map(|c| format!("{} `{}` ({})", c.entry.kind, c.entry.id, c.entry.text))
                .collect::<Vec<_>>()
                .join("; ");
            diags.push(MicroDiagnostic::error(
                "logic_contradiction",
                pkg,
                format!("contradiction among required logic statements: {summary}"),
                "relax one statement's `@strength(...)` or remove the conflicting rule/fact/requirement",
            ));
        } else if let Some(core) = find_minimal_contradiction(&clauses) {
            let summary = core
                .iter()
                .map(|c| format!("{} `{}`", c.entry.kind, c.entry.id))
                .collect::<Vec<_>>()
                .join(", ");
            diags.push(MicroDiagnostic::warning(
                "logic_tradeoff",
                pkg,
                format!("trade-off conflict involving non-required statement: {summary}"),
                "reconcile the conflicting goal/option/assumption",
            ));
        }
    }
}

fn find_minimal_contradiction(clauses: &[Clause]) -> Option<Vec<Clause>> {
    if !derives_false(clauses) {
        return None;
    }
    let mut core = clauses.to_vec();
    let mut idx = 0;
    while idx < core.len() {
        let mut trial = core.clone();
        trial.remove(idx);
        if derives_false(&trial) {
            core = trial;
        } else {
            idx += 1;
        }
    }
    Some(core)
}

fn derives_false(clauses: &[Clause]) -> bool {
    let mut facts: BTreeSet<Atom> = BTreeSet::new();
    for _ in 0..32 {
        let prev_len = facts.len();
        let snapshot: Vec<Atom> = facts.iter().cloned().collect();
        for clause in clauses {
            let mut envs = Vec::new();
            collect_envs(&clause.body, &snapshot, &BTreeMap::new(), &mut envs);
            for env in envs {
                match &clause.head {
                    Head::False => return true,
                    Head::Atom(atom) => {
                        facts.insert(subst_atom(atom, &env));
                    }
                }
            }
        }
        if facts.len() == prev_len {
            break;
        }
    }
    false
}

fn collect_envs(
    body: &[Lit],
    facts: &[Atom],
    env: &BTreeMap<String, String>,
    out: &mut Vec<BTreeMap<String, String>>,
) {
    let Some((first, rest)) = body.split_first() else {
        out.push(env.clone());
        return;
    };
    match first {
        Lit::Neq(a, b) => {
            if subst_term(a, env) != subst_term(b, env) {
                collect_envs(rest, facts, env, out);
            }
        }
        Lit::Pos(atom) => {
            for fact in facts {
                if fact.pred != atom.pred || fact.args.len() != atom.args.len() {
                    continue;
                }
                let mut next = env.clone();
                if unify_atom(atom, fact, &mut next) {
                    collect_envs(rest, facts, &next, out);
                }
            }
        }
    }
}

fn unify_atom(pat: &Atom, fact: &Atom, env: &mut BTreeMap<String, String>) -> bool {
    for (p, f) in pat.args.iter().zip(&fact.args) {
        let Term::Const(fc) = f else { return false };
        match p {
            Term::Const(pc) if pc != fc => return false,
            Term::Var(v) if v != "_" => match env.get(v) {
                Some(bound) if bound != fc => return false,
                Some(_) => {}
                None => {
                    env.insert(v.clone(), fc.clone());
                }
            },
            _ => {}
        }
    }
    true
}

fn subst_term(term: &Term, env: &BTreeMap<String, String>) -> String {
    match term {
        Term::Const(c) => c.clone(),
        Term::Var(v) => env.get(v).cloned().unwrap_or_else(|| v.clone()),
    }
}

fn subst_atom(atom: &Atom, env: &BTreeMap<String, String>) -> Atom {
    Atom {
        pred: atom.pred.clone(),
        args: atom
            .args
            .iter()
            .map(|t| Term::Const(subst_term(t, env)))
            .collect(),
    }
}

fn parse_clause(entry: &LogicEntry) -> Result<Clause, String> {
    let (body_s, head_s) = match entry.text.split_once("=>") {
        Some((b, h)) => (Some(b.trim()), h.trim()),
        None => (None, entry.text.trim()),
    };
    let mut body = Vec::new();
    if let Some(bs) = body_s {
        for part in bs.split("&&") {
            let p = part.trim();
            if let Some((l, r)) = p.split_once("!=") {
                body.push(Lit::Neq(parse_term(l), parse_term(r)));
            } else {
                body.push(Lit::Pos(parse_atom(p)?));
            }
        }
    }
    let head = if head_s == "false" {
        Head::False
    } else {
        Head::Atom(parse_atom(head_s)?)
    };
    Ok(Clause {
        entry: entry.clone(),
        body,
        head,
    })
}

fn parse_atom(s: &str) -> Result<Atom, String> {
    let trimmed = s.trim();
    let Some((pred, rest)) = trimmed.split_once('(') else {
        return Err(format!("expected predicate `name(...)`, got `{trimmed}`"));
    };
    let Some(args_s) = rest.strip_suffix(')') else {
        return Err(format!("missing `)` in `{trimmed}`"));
    };
    let args = if args_s.trim().is_empty() {
        Vec::new()
    } else {
        args_s.split(',').map(parse_term).collect()
    };
    Ok(Atom {
        pred: pred.trim().to_string(),
        args,
    })
}

fn parse_term(s: &str) -> Term {
    let t = s.trim();
    if t == "_" || t.starts_with(|c: char| c.is_ascii_uppercase()) {
        Term::Var(t.to_string())
    } else {
        Term::Const(t.to_string())
    }
}
