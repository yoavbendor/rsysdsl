//! Compile-time logic check for `#[sysml::package]`: requirements, rules and facts that state
//! relations, named values or qualified concepts (no numbers), checked for contradiction while
//! `rustc` expands the package.
//!
//! A statement is a Horn clause:
//!
//! ```text
//! before(dog, window)                                  a fact or requirement (no condition)
//! audience(U) => interesting(plot, U)                  "for every audience"
//! before(X, Y) && before(Y, Z) => before(X, Z)         a rule (transitivity)
//! before(X, X) => false                                a forbidden conclusion
//! optics(W, A) && optics(W, B) && A != B => false      named values exclude each other
//! ```
//!
//! Identifiers that start with an upper-case letter are variables, `_` is a variable that is used
//! once, everything else (lower case or digits) is a constant. The check derives every conclusion
//! (Datalog: it always ends), and if it derives `false` it reports the smallest set of statements
//! it needed: deletion-minimal, so dropping any one of them removes that contradiction.
//! Disjunction ("in some aspect") and numbers are out of scope here; numbers go through `refute`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use proc_macro2::Span;

/// What a statement is, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Requirement,
    Fact,
    Rule,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Requirement => "requirement",
            Kind::Fact => "fact",
            Kind::Rule => "rule",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Term {
    Const(String),
    Var(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Atom {
    pred: String,
    args: Vec<Term>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Lit {
    Pos(Atom),
    Neq(Term, Term),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Head {
    Atom(Atom),
    False,
}

/// How binding a requirement is (`#[sysml::requirement(strength = "...")]`). Only a contradiction
/// among `required` statements (with the package's rules and facts) fails the build; one that needs
/// a weaker statement is a trade-off, reported as a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strength {
    /// Must hold (`shall`, `must`; the default).
    Required,
    /// Wanted, to be traded off (`should`, "as a goal").
    Goal,
    /// Allowed, not demanded (`may`).
    Option,
    /// A fact about the environment or another party the design relies on (a launch-provider spec's `will`).
    Assumption,
    /// Informative text kept for context.
    Info,
}

impl Strength {
    pub const NAMES: &'static str = "required, goal, option, assumption, info";

    pub fn parse(s: &str) -> Option<Strength> {
        Some(match s {
            "required" => Strength::Required,
            "goal" => Strength::Goal,
            "option" => Strength::Option,
            "assumption" => Strength::Assumption,
            "info" => Strength::Info,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Strength::Required => "required",
            Strength::Goal => "goal",
            Strength::Option => "option",
            Strength::Assumption => "assumption",
            Strength::Info => "info",
        }
    }
}

/// One parsed statement.
#[derive(Debug, Clone)]
pub struct Clause {
    pub kind: Kind,
    pub id: String,
    pub text: String,
    pub span: Span,
    /// Rules and facts are `Required`: they are what the package takes as true.
    pub strength: Strength,
    body: Vec<Lit>,
    head: Head,
}

// ------------------------------------------------------------------ parsing

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    LParen,
    RParen,
    Comma,
    And,
    Implies,
    Neq,
}

fn tokenize(s: &str) -> Result<Vec<Tok>, String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < b.len() && ((b[i] as char).is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(s[start..i].to_string()));
        } else {
            let two = s.get(i..i + 2).unwrap_or("");
            let (tok, len) = match (c, two) {
                (_, "&&") => (Tok::And, 2),
                (_, "=>") => (Tok::Implies, 2),
                (_, "!=") => (Tok::Neq, 2),
                ('(', _) => (Tok::LParen, 1),
                (')', _) => (Tok::RParen, 1),
                (',', _) => (Tok::Comma, 1),
                _ => return Err(format!("unexpected `{c}`")),
            };
            out.push(tok);
            i += len;
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    fresh: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn ident(&mut self, what: &str) -> Result<String, String> {
        match self.next() {
            Some(Tok::Ident(s)) => Ok(s),
            other => Err(format!("expected {what}, found {}", show(other.as_ref()))),
        }
    }

    fn term(&mut self) -> Result<Term, String> {
        let s = self.ident("a constant or a variable")?;
        Ok(if s == "_" {
            self.fresh += 1;
            Term::Var(format!("_{}", self.fresh))
        } else if s.starts_with(|c: char| c.is_ascii_uppercase()) {
            Term::Var(s)
        } else {
            Term::Const(s)
        })
    }

    fn atom_or_neq(&mut self) -> Result<Lit, String> {
        let save = self.pos;
        let first = self.term()?;
        if self.peek() == Some(&Tok::Neq) {
            self.pos += 1;
            return Ok(Lit::Neq(first, self.term()?));
        }
        self.pos = save;
        let pred = self.ident("a relation name")?;
        if !pred.starts_with(|c: char| c.is_ascii_lowercase()) {
            return Err(format!(
                "relation `{pred}` must start with a lower-case letter"
            ));
        }
        let mut args = Vec::new();
        if self.peek() == Some(&Tok::LParen) {
            self.pos += 1;
            loop {
                args.push(self.term()?);
                match self.next() {
                    Some(Tok::Comma) => {}
                    Some(Tok::RParen) => break,
                    other => {
                        return Err(format!(
                            "expected `,` or `)`, found {}",
                            show(other.as_ref())
                        ))
                    }
                }
            }
        }
        Ok(Lit::Pos(Atom { pred, args }))
    }
}

fn show(t: Option<&Tok>) -> String {
    match t {
        None => "the end".into(),
        Some(Tok::Ident(s)) => format!("`{s}`"),
        Some(Tok::LParen) => "`(`".into(),
        Some(Tok::RParen) => "`)`".into(),
        Some(Tok::Comma) => "`,`".into(),
        Some(Tok::And) => "`&&`".into(),
        Some(Tok::Implies) => "`=>`".into(),
        Some(Tok::Neq) => "`!=`".into(),
    }
}

fn vars_of(t: &Term, out: &mut BTreeSet<String>) {
    if let Term::Var(v) = t {
        out.insert(v.clone());
    }
}

/// Parse one statement and check that every variable of the conclusion and of each `!=` is bound
/// by a relation in the condition (so the statement means something for finitely many values).
pub fn parse_clause(kind: Kind, id: &str, text: &str, span: Span) -> Result<Clause, String> {
    let mut p = Parser {
        toks: tokenize(text)?,
        pos: 0,
        fresh: 0,
    };
    let mut lits = vec![p.atom_or_neq()?];
    let mut head = None;
    while let Some(t) = p.next() {
        match t {
            Tok::And if head.is_none() => lits.push(p.atom_or_neq()?),
            Tok::Implies if head.is_none() => {
                head = Some(match p.peek() {
                    Some(Tok::Ident(s)) if s == "false" && p.toks.len() == p.pos + 1 => {
                        p.pos += 1;
                        Head::False
                    }
                    _ => match p.atom_or_neq()? {
                        Lit::Pos(a) => Head::Atom(a),
                        Lit::Neq(..) => return Err("a conclusion cannot be `!=`".into()),
                    },
                });
            }
            other => return Err(format!("unexpected {}", show(Some(&other)))),
        }
    }
    let (body, head) = match head {
        Some(h) => (lits, h),
        None if lits.len() == 1 => match lits.pop() {
            Some(Lit::Pos(a)) => (Vec::new(), Head::Atom(a)),
            _ => return Err("a statement without `=>` must be a single relation".into()),
        },
        None => return Err("a condition with `&&` needs `=> conclusion`".into()),
    };
    let mut bound = BTreeSet::new();
    for l in &body {
        if let Lit::Pos(a) = l {
            a.args.iter().for_each(|t| vars_of(t, &mut bound));
        }
    }
    let mut needed = BTreeSet::new();
    if let Head::Atom(a) = &head {
        a.args.iter().for_each(|t| vars_of(t, &mut needed));
        if a.args
            .iter()
            .any(|t| matches!(t, Term::Var(v) if v.starts_with('_')))
        {
            return Err(
                "`_` cannot appear in a conclusion: name the variable and bind it in a condition"
                    .into(),
            );
        }
    }
    for l in &body {
        if let Lit::Neq(a, b) = l {
            vars_of(a, &mut needed);
            vars_of(b, &mut needed);
        }
    }
    if let Some(v) = needed.difference(&bound).next() {
        return Err(format!(
            "variable `{v}` is not bound: it must appear in a relation before `=>` (for \"every X\", add a condition such as `audience(X)`)"
        ));
    }
    Ok(Clause {
        strength: Strength::Required,
        kind,
        id: id.to_string(),
        text: text.to_string(),
        span,
        body,
        head,
    })
}

// ------------------------------------------------------------------ evaluation

type Fact = (String, Vec<String>);

#[derive(Clone)]
struct Derivation {
    clause: usize,
    premises: Vec<Fact>,
}

/// Facts derived beyond this stop the check (a guard on compile time, not a semantic limit).
const MAX_FACTS: usize = 100_000;

enum Outcome {
    Consistent,
    /// The clauses (indices) used to derive `false`.
    Contradiction(BTreeSet<usize>),
    TooBig,
}

fn ground(t: &Term, env: &HashMap<String, String>) -> Option<String> {
    match t {
        Term::Const(c) => Some(c.clone()),
        Term::Var(v) => env.get(v).cloned(),
    }
}

/// All ways the positive literals `body[i..]` match known facts, extending `env`.
fn matches(
    body: &[&Atom],
    facts_by_pred: &HashMap<&str, Vec<&Fact>>,
    env: &mut HashMap<String, String>,
    used: &mut Vec<Fact>,
    out: &mut Vec<(HashMap<String, String>, Vec<Fact>)>,
) {
    let Some((first, rest)) = body.split_first() else {
        out.push((env.clone(), used.clone()));
        return;
    };
    for fact in facts_by_pred.get(first.pred.as_str()).into_iter().flatten() {
        if fact.1.len() != first.args.len() {
            continue;
        }
        let mut added = Vec::new();
        let mut ok = true;
        for (t, v) in first.args.iter().zip(&fact.1) {
            match t {
                Term::Const(c) => ok &= c == v,
                Term::Var(name) => match env.get(name) {
                    Some(bound) => ok &= bound == v,
                    None => {
                        env.insert(name.clone(), v.clone());
                        added.push(name.clone());
                    }
                },
            }
            if !ok {
                break;
            }
        }
        if ok {
            used.push((*fact).clone());
            matches(rest, facts_by_pred, env, used, out);
            used.pop();
        }
        for name in added {
            env.remove(&name);
        }
    }
}

fn run(clauses: &[Clause], active: &BTreeSet<usize>) -> Outcome {
    let mut known: BTreeMap<Fact, Derivation> = BTreeMap::new();
    loop {
        let snapshot: Vec<Fact> = known.keys().cloned().collect();
        let mut facts_by_pred: HashMap<&str, Vec<&Fact>> = HashMap::new();
        for f in &snapshot {
            facts_by_pred.entry(f.0.as_str()).or_default().push(f);
        }
        let mut new: Vec<(Fact, Derivation)> = Vec::new();
        for &ci in active {
            let c = &clauses[ci];
            let pos: Vec<&Atom> = c
                .body
                .iter()
                .filter_map(|l| match l {
                    Lit::Pos(a) => Some(a),
                    Lit::Neq(..) => None,
                })
                .collect();
            let mut found = Vec::new();
            matches(
                &pos,
                &facts_by_pred,
                &mut HashMap::new(),
                &mut Vec::new(),
                &mut found,
            );
            for (env, premises) in found {
                let neq_ok = c.body.iter().all(|l| match l {
                    Lit::Neq(a, b) => ground(a, &env) != ground(b, &env),
                    Lit::Pos(_) => true,
                });
                if !neq_ok {
                    continue;
                }
                match &c.head {
                    Head::False => {
                        let mut used = BTreeSet::from([ci]);
                        let mut seen: BTreeSet<Fact> = BTreeSet::new();
                        let mut stack = premises;
                        while let Some(f) = stack.pop() {
                            if !seen.insert(f.clone()) {
                                continue;
                            }
                            if let Some(d) = known.get(&f) {
                                used.insert(d.clause);
                                stack.extend(d.premises.iter().cloned());
                            }
                        }
                        return Outcome::Contradiction(used);
                    }
                    Head::Atom(a) => {
                        let args: Option<Vec<String>> =
                            a.args.iter().map(|t| ground(t, &env)).collect();
                        let Some(args) = args else { continue };
                        let fact = (a.pred.clone(), args);
                        if !known.contains_key(&fact) && !new.iter().any(|(f, _)| *f == fact) {
                            new.push((
                                fact,
                                Derivation {
                                    clause: ci,
                                    premises,
                                },
                            ));
                        }
                    }
                }
            }
        }
        if new.is_empty() {
            return Outcome::Consistent;
        }
        known.extend(new);
        if known.len() > MAX_FACTS {
            return Outcome::TooBig;
        }
    }
}

/// The result of checking one package's statements.
pub enum Verdict {
    Consistent,
    /// Indices of the statements in a deletion-minimal contradiction, requirements first.
    Contradiction(Vec<usize>),
    /// The check stopped before finishing (too many derived facts).
    GaveUp,
}

/// Check the statements; on a contradiction, shrink it until no statement can be dropped.
pub fn check(clauses: &[Clause]) -> Verdict {
    check_among(clauses, (0..clauses.len()).collect())
}

/// [`check`] over the statements in `all` only.
pub fn check_among(clauses: &[Clause], all: BTreeSet<usize>) -> Verdict {
    let mut core = match run(clauses, &all) {
        Outcome::Consistent => return Verdict::Consistent,
        Outcome::TooBig => return Verdict::GaveUp,
        Outcome::Contradiction(c) => c,
    };
    for ci in core.clone() {
        if !core.contains(&ci) {
            continue;
        }
        let mut without = core.clone();
        without.remove(&ci);
        if let Outcome::Contradiction(smaller) = run(clauses, &without) {
            core = smaller;
        }
    }
    let mut out: Vec<usize> = core.into_iter().collect();
    out.sort_by_key(|&i| (clauses[i].kind, clauses[i].id.clone()));
    Verdict::Contradiction(out)
}

/// Relations used with two different numbers of arguments, or used in a condition that no
/// statement ever concludes (almost always a misspelling).
pub fn shape_errors(clauses: &[Clause]) -> Vec<(usize, String)> {
    let mut arity: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut concluded: BTreeSet<String> = BTreeSet::new();
    let mut errors = Vec::new();
    let mut atoms =
        |ci: usize, a: &Atom, errors: &mut Vec<(usize, String)>| match arity.get(&a.pred) {
            Some(&(n, first)) if n != a.args.len() => errors.push((
                ci,
                format!(
                    "relation `{}` takes {} argument(s) in `{}` but {} here",
                    a.pred,
                    n,
                    clauses[first].text,
                    a.args.len()
                ),
            )),
            Some(_) => {}
            None => {
                arity.insert(a.pred.clone(), (a.args.len(), ci));
            }
        };
    for (ci, c) in clauses.iter().enumerate() {
        if let Head::Atom(a) = &c.head {
            atoms(ci, a, &mut errors);
            concluded.insert(a.pred.clone());
        }
        for l in &c.body {
            if let Lit::Pos(a) = l {
                atoms(ci, a, &mut errors);
            }
        }
    }
    for (ci, c) in clauses.iter().enumerate() {
        for l in &c.body {
            if let Lit::Pos(a) = l {
                if !concluded.contains(&a.pred) {
                    errors.push((
                        ci,
                        format!(
                            "no statement concludes `{}`, so this condition can never hold (misspelled, or a missing fact?)",
                            a.pred
                        ),
                    ));
                }
            }
        }
    }
    errors
}

/// The message shown at each statement of a contradiction.
pub fn contradiction_message(clauses: &[Clause], core: &[usize], at: usize) -> String {
    let c = &clauses[at];
    let mut msg = format!(
        "logic contradiction: this {} ({}) is one of {} statements that cannot all hold:",
        c.kind.label(),
        c.id,
        core.len()
    );
    push_core(&mut msg, clauses, core);
    msg.push_str("\nhelp: drop or change one of these, or check that the rule applies here");
    msg
}

fn push_core(msg: &mut String, clauses: &[Clause], core: &[usize]) {
    for &i in core {
        let o = &clauses[i];
        let strength = match (o.kind, o.strength) {
            (Kind::Requirement, s) => format!(" [{}]", s.name()),
            _ => String::new(),
        };
        msg.push_str(&format!(
            "\n  - {} {}{}: {}",
            o.kind.label(),
            o.id,
            strength,
            o.text
        ));
    }
}

/// The warning for a contradiction that needs at least one statement weaker than `required`.
pub fn trade_off_message(clauses: &[Clause], core: &[usize]) -> String {
    let mut msg = format!(
        "logic trade-off: these {} statements cannot all hold:",
        core.len()
    );
    push_core(&mut msg, clauses, core);
    msg.push_str(
        "\nThe required ones are consistent; the weaker ones (goal, option, assumption, info) conflict with them. \
         Decide which gives way, or check the strength each was given and its evidence.",
    );
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cl(kind: Kind, id: &str, text: &str) -> Clause {
        parse_clause(kind, id, text, Span::call_site()).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn ids(cs: &[Clause]) -> Option<Vec<String>> {
        match check(cs) {
            Verdict::Consistent => None,
            Verdict::Contradiction(core) => {
                Some(core.into_iter().map(|i| cs[i].id.clone()).collect())
            }
            Verdict::GaveUp => panic!("gave up"),
        }
    }

    /// Dropping any one statement of the reported set leaves the rest consistent.
    fn assert_minimal(cs: &[Clause]) {
        let Verdict::Contradiction(core) = check(cs) else {
            panic!("expected a contradiction")
        };
        for &drop in &core {
            let rest: Vec<Clause> = core
                .iter()
                .filter(|&&i| i != drop)
                .map(|&i| cs[i].clone())
                .collect();
            assert!(
                matches!(check(&rest), Verdict::Consistent),
                "still contradictory without {}",
                cs[drop].id
            );
        }
    }

    fn order_rules() -> Vec<Clause> {
        vec![
            cl(
                Kind::Rule,
                "trans",
                "before(X, Y) && before(Y, Z) => before(X, Z)",
            ),
            cl(Kind::Rule, "irrefl", "before(X, X) => false"),
        ]
    }

    #[test]
    fn four_relations_are_consistent() {
        let mut cs = order_rules();
        for (i, (a, b)) in [("a", "b"), ("c", "d"), ("a", "d"), ("c", "b")]
            .iter()
            .enumerate()
        {
            cs.push(cl(
                Kind::Requirement,
                &format!("R{}", i + 1),
                &format!("before({a}, {b})"),
            ));
        }
        assert_eq!(ids(&cs), None);
    }

    #[test]
    fn a_cycle_names_requirements_fact_and_rules() {
        let mut cs = order_rules();
        cs.push(cl(Kind::Requirement, "R1", "before(dog, window)"));
        cs.push(cl(Kind::Requirement, "R2", "before(window, cat)"));
        assert_eq!(ids(&cs), None);
        cs.push(cl(Kind::Fact, "F1", "before(cat, dog)"));
        assert_eq!(ids(&cs).unwrap(), ["R1", "R2", "F1", "irrefl", "trans"]);
    }

    #[test]
    fn the_core_is_minimal() {
        let mut cs = order_rules();
        cs.push(cl(Kind::Requirement, "R1", "before(a, b)"));
        cs.push(cl(Kind::Requirement, "R2", "before(b, a)"));
        cs.push(cl(Kind::Requirement, "R3", "before(b, c)"));
        cs.push(cl(Kind::Requirement, "R4", "before(c, a)"));
        let core = ids(&cs).unwrap();
        // two cycles exist (a-b, and a-b-c); the core holds one of them, with nothing extra
        assert!(
            core == ["R1", "R2", "irrefl", "trans"]
                || core == ["R1", "R3", "R4", "irrefl", "trans"],
            "{core:?}"
        );
        assert_minimal(&cs);
    }

    #[test]
    fn named_values_exclude_each_other() {
        let rule = cl(
            Kind::Rule,
            "one_value",
            "optics(W, A) && optics(W, B) && A != B => false",
        );
        let opaque = cl(Kind::Requirement, "R1", "optics(window, opaque)");
        let clear = cl(Kind::Requirement, "R2", "optics(window, transparent)");
        assert_eq!(ids(&[rule.clone(), opaque.clone()]), None);
        assert_eq!(
            ids(&[rule, opaque, clear]).unwrap(),
            ["R1", "R2", "one_value"]
        );
    }

    #[test]
    fn qualified_concepts_and_every_audience() {
        let cs = vec![
            cl(
                Kind::Rule,
                "exclude",
                "boring(A, U) && interesting(A, U) => false",
            ),
            cl(Kind::Fact, "aud1", "audience(critics)"),
            cl(Kind::Fact, "aud2", "audience(children)"),
            cl(Kind::Requirement, "R1", "boring(plot, children)"),
            cl(
                Kind::Requirement,
                "R2",
                "audience(U) => interesting(ideas, U)",
            ),
        ];
        assert_eq!(ids(&cs), None);
        let mut more = cs.clone();
        more.push(cl(
            Kind::Requirement,
            "R3",
            "audience(U) => interesting(plot, U)",
        ));
        assert_eq!(ids(&more).unwrap(), ["R1", "R3", "aud2", "exclude"]);
    }

    #[test]
    fn rigid_bodies_with_room() {
        let mut cs = vec![
            cl(
                Kind::Rule,
                "antisym",
                "rigid_convex(P) && rigid_convex(Q) && fits(P, Q) && fits(Q, P) => congruent(P, Q)",
            ),
            cl(Kind::Rule, "room", "fits_with_room(P, Q) => fits(P, Q)"),
            cl(
                Kind::Rule,
                "room_not_congruent",
                "fits_with_room(P, Q) && congruent(P, Q) => false",
            ),
            cl(Kind::Fact, "kind_a", "rigid_convex(a)"),
            cl(Kind::Fact, "kind_b", "rigid_convex(b)"),
            cl(Kind::Requirement, "R1", "fits(a, b)"),
            cl(Kind::Requirement, "R2", "fits(b, a)"),
        ];
        assert_eq!(ids(&cs), None);
        cs.push(cl(Kind::Requirement, "R3", "fits_with_room(a, b)"));
        // `fits(a, b)` comes from R1 or, through `room`, from R3: either set is minimal
        let core = ids(&cs).unwrap();
        assert!(
            core.contains(&"R2".to_string())
                && core.contains(&"R3".to_string())
                && core.contains(&"antisym".to_string()),
            "{core:?}"
        );
        assert_minimal(&cs);
    }

    #[test]
    fn parse_errors_are_explained() {
        let err = |t: &str| parse_clause(Kind::Rule, "x", t, Span::call_site()).unwrap_err();
        assert!(err("before(X, Y) => before(X, Z)").contains("variable `Z` is not bound"));
        assert!(err("interesting(plot, U)").contains("variable `U` is not bound"));
        assert!(err("p(X) && X != Y => false").contains("`Y` is not bound"));
        assert!(err("p(a) && q(b)").contains("needs `=> conclusion`"));
        assert!(err("p(a) => q(_)").contains("`_` cannot appear in a conclusion"));
        assert!(err("p(a) => ").contains("expected"));
        assert!(err("p(a; b)").contains("unexpected `;`"));
    }

    #[test]
    fn misspelled_and_mismatched_relations() {
        let cs = vec![
            cl(Kind::Rule, "irrefl", "befor(X, X) => false"),
            cl(Kind::Requirement, "R1", "before(a, b)"),
            cl(Kind::Requirement, "R2", "before(a, b, c)"),
        ];
        let errs: Vec<String> = shape_errors(&cs).into_iter().map(|(_, e)| e).collect();
        assert!(
            errs.iter()
                .any(|e| e.contains("no statement concludes `befor`")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("takes 2 argument(s)")),
            "{errs:?}"
        );
    }
}

// ------------------------------------------------------------------ the package macro's side

/// `#[sysml::logic_rule(id = "trans", "before(X, Y) && before(Y, Z) => before(X, Z)")]`
/// (also `logic_fact`): an id and the statement.
struct LogicArgs {
    id: Option<syn::LitStr>,
    text: syn::LitStr,
}

impl syn::parse::Parse for LogicArgs {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut id = None;
        if input.peek(syn::Ident) && input.peek2(syn::Token![=]) {
            let key: syn::Ident = input.parse()?;
            if key != "id" {
                return Err(syn::Error::new_spanned(key, "expected `id = \"...\"`"));
            }
            input.parse::<syn::Token![=]>()?;
            id = Some(input.parse()?);
            input.parse::<syn::Token![,]>()?;
        }
        let text = input.parse()?;
        Ok(LogicArgs { id, text })
    }
}

fn requirement_id(s: &syn::ItemStruct) -> String {
    requirement_kv(s)
        .and_then(|kv| kv.get_str("id"))
        .unwrap_or_else(|| s.ident.to_string())
}

fn requirement_kv(s: &syn::ItemStruct) -> Option<crate::util::KvArgs> {
    s.attrs
        .iter()
        .find(|a| crate::util::is_sysml_attr(a, "requirement"))
        .and_then(|a| a.parse_args::<crate::util::KvArgs>().ok())
}

/// The requirement's strength; an unknown value is reported by `#[sysml::requirement]` itself.
fn requirement_strength(s: &syn::ItemStruct) -> Strength {
    requirement_kv(s)
        .and_then(|kv| kv.get_str("strength"))
        .and_then(|v| Strength::parse(&v))
        .unwrap_or(Strength::Required)
}

/// Collect the package's logic statements (rules and facts on the module, `require_logic` on its
/// requirements), check them, and return compile errors: parse errors at the statement, and for
/// a contradiction one error at every statement of the minimal set.
pub fn package_errors(
    mod_attrs: &[syn::Attribute],
    items: &[syn::Item],
) -> Option<proc_macro2::TokenStream> {
    use crate::util::is_sysml_attr;
    let mut clauses = Vec::new();
    let mut errors: Vec<syn::Error> = Vec::new();
    for a in mod_attrs {
        for (name, kind) in [("logic_rule", Kind::Rule), ("logic_fact", Kind::Fact)] {
            if !is_sysml_attr(a, name) {
                continue;
            }
            let args = match a.parse_args::<LogicArgs>() {
                Ok(args) => args,
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            };
            let Some(id) = args.id.as_ref().map(|i| i.value()) else {
                errors.push(syn::Error::new_spanned(
                    a,
                    format!(
                        "`#[sysml::{name}]` needs an id: `#[sysml::{name}(id = \"...\", \"...\")]`"
                    ),
                ));
                continue;
            };
            match parse_clause(kind, &id, &args.text.value(), args.text.span()) {
                Ok(c) => clauses.push(c),
                Err(e) => errors.push(syn::Error::new(
                    args.text.span(),
                    format!("in {} `{id}`: {e}", kind.label()),
                )),
            }
        }
    }
    for item in items {
        misplaced_rules(item, &mut errors);
    }
    for item in items {
        let syn::Item::Struct(s) = item else { continue };
        let logic: Vec<&syn::Attribute> = s
            .attrs
            .iter()
            .filter(|a| is_sysml_attr(a, "require_logic"))
            .collect();
        if logic.is_empty() {
            continue;
        }
        if !s.attrs.iter().any(|a| is_sysml_attr(a, "requirement")) {
            errors.push(syn::Error::new_spanned(
                logic[0],
                "`#[sysml::require_logic]` belongs on a `#[sysml::requirement]`",
            ));
            continue;
        }
        let id = requirement_id(s);
        let strength = requirement_strength(s);
        for a in logic {
            match a.parse_args::<syn::LitStr>() {
                Ok(text) => {
                    match parse_clause(Kind::Requirement, &id, &text.value(), text.span()) {
                        Ok(c) => clauses.push(Clause { strength, ..c }),
                        Err(e) => errors.push(syn::Error::new(
                            text.span(),
                            format!("in requirement `{id}`: {e}"),
                        )),
                    }
                }
                Err(e) => errors.push(e),
            }
        }
    }
    {
        for (ci, e) in shape_errors(&clauses) {
            errors.push(syn::Error::new(clauses[ci].span, e));
        }
    }
    let mut warning = proc_macro2::TokenStream::new();
    if errors.is_empty() {
        // Required statements first: only a contradiction among them is an error. With every
        // statement, a contradiction must then need a weaker one: a trade-off, warned about.
        let required: BTreeSet<usize> = (0..clauses.len())
            .filter(|&i| clauses[i].strength == Strength::Required)
            .collect();
        let gave_up = || {
            syn::Error::new(
                Span::call_site(),
                format!("logic check stopped after deriving {MAX_FACTS} conclusions: split the package or narrow the rules"),
            )
        };
        match check_among(&clauses, required) {
            Verdict::Contradiction(core) => {
                for &i in &core {
                    errors.push(syn::Error::new(
                        clauses[i].span,
                        contradiction_message(&clauses, &core, i),
                    ));
                }
            }
            Verdict::GaveUp => errors.push(gave_up()),
            Verdict::Consistent => match check(&clauses) {
                Verdict::Consistent => {}
                Verdict::GaveUp => errors.push(gave_up()),
                Verdict::Contradiction(core) => {
                    let at = core
                        .iter()
                        .copied()
                        .find(|&i| clauses[i].strength != Strength::Required)
                        .unwrap_or(core[0]);
                    warning =
                        trade_off_warning(&trade_off_message(&clauses, &core), clauses[at].span);
                }
            },
        }
    }
    let mut all = errors.into_iter();
    let Some(mut first) = all.next() else {
        return if warning.is_empty() {
            None
        } else {
            Some(warning)
        };
    };
    all.for_each(|e| first.combine(e));
    Some(first.to_compile_error())
}

/// `#[sysml::logic_rule]` / `#[sysml::logic_fact]` on an item inside the package instead of on the
/// package module: an error that says where they go.
fn misplaced_rules(item: &syn::Item, errors: &mut Vec<syn::Error>) {
    let attrs: &[syn::Attribute] = match item {
        syn::Item::Struct(s) => &s.attrs,
        syn::Item::Enum(e) => &e.attrs,
        syn::Item::Fn(f) => &f.attrs,
        syn::Item::Const(c) => &c.attrs,
        syn::Item::Static(s) => &s.attrs,
        syn::Item::Mod(m) => &m.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Trait(t) => &t.attrs,
        _ => return,
    };
    for a in attrs {
        for name in ["logic_rule", "logic_fact"] {
            if crate::util::is_sysml_attr(a, name) {
                errors.push(syn::Error::new_spanned(
                    a,
                    format!(
                        "`#[sysml::{name}]` goes on the package module, under `#[sysml::package]`, not on an item \
                         inside it:\n\
                         #[sysml::package(name = \"...\")]\n\
                         #[sysml::logic_rule(id = \"one_mode\", \"mode(P, A) && mode(P, B) && A != B => false\")]\n\
                         pub mod requirements {{ ... }}"
                    ),
                ));
            }
        }
    }
}

/// A compiler warning from a proc macro on stable Rust: the use of a deprecated item, whose note
/// is the message, placed at `span`.
fn trade_off_warning(msg: &str, span: Span) -> proc_macro2::TokenStream {
    let use_it = quote::quote_spanned!(span=> let _ = LogicTradeOff;);
    quote::quote! {
        const _: () = {
            #[deprecated(note = #msg)]
            struct LogicTradeOff;
            #use_it
        };
    }
}
