//! Requirements that state relations, named values or qualified concepts (no numbers) are checked
//! for contradiction while `rustc` expands `#[sysml::package]`: a contradiction fails the build,
//! with an error at every requirement, fact and rule of the smallest clashing set.

#[test]
fn logic_contradictions_fail_the_build() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/logic_consistent.rs");
    t.compile_fail("tests/ui/bad_logic_cycle.rs");
    t.compile_fail("tests/ui/bad_logic_bodies.rs");
    t.compile_fail("tests/ui/bad_logic_play.rs");
    t.compile_fail("tests/ui/bad_logic_window.rs");
    t.compile_fail("tests/ui/bad_logic_statement.rs");
}

/// Only a contradiction among `required` statements fails the build; one that needs a goal,
/// option, assumption or info statement is a trade-off, reported as a warning.
#[test]
fn weaker_statements_make_trade_offs() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/logic_trade_off.rs");
    t.compile_fail("tests/ui/bad_logic_trade_off.rs");
    t.compile_fail("tests/ui/bad_logic_required_wins.rs");
    t.compile_fail("tests/ui/bad_strength.rs");
    t.compile_fail("tests/ui/bad_logic_misplaced.rs");
}
