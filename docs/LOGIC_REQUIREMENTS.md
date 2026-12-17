# Logic requirements: contradictions without numbers

`#[sysml::require_constraint]` checks numbers. Many requirements state relations, named values or
qualified concepts instead: *the window is opaque*, *the dog gets in and the cat stays in*, *the play
is boring but interesting*. `#[sysml::package]` checks those for contradiction **while `rustc`
expands the package**: a contradiction fails the build, with one error at every requirement, fact
and rule of the smallest set that cannot all hold.

## Writing them

```rust
#[sysml::package(name = "PetWindow")]
#[sysml::logic_rule(id = "trans", "before(X, Y) && before(Y, Z) => before(X, Z)")]
#[sysml::logic_rule(id = "irrefl", "before(X, X) => false")]
#[sysml::logic_fact(id = "F1", "before(cat, dog)")]
pub mod pet_window {
    use super::*;

    /// The window is large enough to admit the dog.
    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("before(dog, window)")]
    #[derive(Default)]
    pub struct DogGetsIn;

    /// The window is small enough to keep the cat in.
    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("before(window, cat)")]
    #[derive(Default)]
    pub struct CatStaysIn;
}
```

```text
error: logic contradiction: this requirement (R1) is one of 5 statements that cannot all hold:
         - requirement R1: before(dog, window)
         - requirement R2: before(window, cat)
         - fact F1: before(cat, dog)
         - rule irrefl: before(X, X) => false
         - rule trans: before(X, Y) && before(Y, Z) => before(X, Z)
  --> src/lib.rs:13:28
```

- `#[sysml::require_logic("...")]` on a `#[sysml::requirement]`: what the requirement states. It
  also appears in the requirement's doc as a `Logic: ...` line, so the emitted SysML shows it.
- `#[sysml::logic_rule(id = "...", "...")]` on the package module: domain knowledge (how a relation
  or concept behaves).
- `#[sysml::logic_fact(id = "...", "...")]` on the package module: a statement about this world
  (the cat is smaller than the dog; these are the audiences).

The rules and facts are reported like requirements: a contradiction that needs the fact *cat < dog*
says so, and drops away for a chihuahua.

## The statement language

| form | meaning |
|---|---|
| `before(dog, window)` | a relation holds |
| `audience(U) => interesting(plot, U)` | for every audience |
| `before(X, Y) && before(Y, Z) => before(X, Z)` | a rule |
| `before(X, X) => false` | a forbidden conclusion |
| `optics(W, A) && optics(W, B) && A != B => false` | named values exclude each other |

Upper-case identifiers are variables, `_` is a variable used once, everything else is a constant.
Every variable in the conclusion or in a `!=` must appear in a relation before `=>` ("for every X"
needs a condition such as `audience(X)`); a relation used with two argument counts, or in a
condition that nothing concludes, is a compile error (a misspelling, almost always).

## What it decides, and what not

The check derives every conclusion of the statements (Datalog: it always ends) and fails if it
derives `false`. The reported set is deletion-minimal: dropping any one statement removes that
contradiction. When two contradictions exist, one is reported; fix it and build again.

## Strength: errors and trade-offs

A requirement says how binding it is:
`#[sysml::requirement(id = "R2", strength = "goal", strength_evidence = "Priority: Medium")]`. The
strengths are `required` (the default), `goal`, `option`, `assumption` (what another party or the
environment guarantees) and `info`. The strength and its evidence become a `Strength: ...` line in
the requirement's doc, and `<R as SysmlRequirementCore>::STRENGTH` holds the strength.

The check runs twice. First over the `required` statements with the package's rules and facts: a
contradiction there fails the build, and the message names only those statements, even when a
weaker one clashes too. Then over everything: a contradiction that appears only now needs a goal,
option, assumption or info statement. That is a trade-off, not an error. It is reported as a
compiler warning at the weaker statement ("logic trade-off: these 3 statements cannot all hold",
each listed with its strength). `#![deny(deprecated)]` turns trade-offs into errors.

Documents do not agree on what their words mean (one spec's `will` binds, another's is
informative, a third's is what the launch provider guarantees). So strength is set per requirement,
from the evidence: a tag or field on the item, then what that page says its words mean, then the
verb. `tools/modeling_loop/req_finder.py` prints a hint for each candidate.

Out of scope: disjunction and "some" (*boring in some aspect*), numbers (use
`require_constraint` and `rsysdsl refute`), and rules shared between packages (each package checks
its own statements).

Examples that compile and that fail: `crates/sysml-dsl/tests/ui/logic_consistent.rs` and
`crates/sysml-dsl/tests/ui/bad_logic_*.rs` (run by `crates/sysml-dsl/tests/logic_contradictions.rs`).
