//! Each code that has an example: the wrong model gives it and the repaired one does not. The page
//! `docs/CODES.md` is written from the table and these examples: `UPDATE_DOCS=1 cargo test -p
//! sysml-micro --test codes`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use sysml_ir::codes::{self, GROUPS};
use sysml_micro::{review_requirements, MicroDiagnostic, MicroSession};

const EXAMPLES: &str = include_str!("fixtures/codes.txt");
const PAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/CODES.md");

/// The codes that have no example yet. This list may only get shorter.
const WITHOUT: &[&str] = &[
    "empty_model",
    "file_not_read",
    "unused_calc",
    "untyped_connections",
    "unclassified_interfaces",
    "unconnected_port",
    "FSM-UNREACHABLE",
    "dead_end_state",
    "overlapping_guards",
    "skipped_steps",
    "unperformed_action",
    "flat_god_assembly",
    "wide_part",
    "repeated_sibling_part",
    "repeated_sibling_attribute",
    "renamed_inherited_attribute",
    "inherited_std_default",
    "count_attribute_instead_of_multiplicity",
    "orphan_part_def",
    "unused_definition",
    "missing_doc",
    "missing_physical_unit",
    "duplicate-requirement-id",
    "requirement-fails",
    "requirement-not-judged",
    "requirement-evaluation-error",
    "requirement-not-satisfied",
    "orphan-requirement",
    "uncoupled-requirement",
    "paper_satisfy",
    "prose-only-requirement",
    "no-requirements",
    "tautological_requirement",
    "tautological-requirement",
    "hollow-requirement",
    "hollow-requirement-strict",
    "unverified_requirement",
    "unverified-constrained-requirement",
    "unverified-release-requirement",
    "req_named_as_item",
    "req_value_of_nothing",
    "tbd-overdue",
    "missing-safe-state",
    "missing_safe_state",
    "E003",
    "E004",
    "W001",
    "PL003",
    "PL004",
    "PL005",
    "PL006",
    "PL007",
    "frozen_package",
    "unchecked_model",
    "unused_allowance",
    "emit_failed",
    "R001",
    "R002",
    "R003",
    "R004",
    "R005",
    "net_syntax",
    "net_shared_port",
    "net_mac_clash",
    "net_ip_clash",
    "net_l2_loop",
    "net_vlan_mismatch",
    "net_link_overload",
    "net_coherent_burst_backlog",
    "net_buffer_overflow_risk",
    "net_management_overload",
    "net_processor_overload",
    "audit",
    "lint",
    "product_audit",
];

/// Each code with its wrong and its repaired model.
fn examples() -> BTreeMap<&'static str, (&'static str, &'static str)> {
    let mut out = BTreeMap::new();
    for case in EXAMPLES.split("== ").skip(1) {
        let (id, models) = case.split_once('\n').unwrap();
        let (wrong, right) = models.split_once("-- right\n").unwrap();
        let old = out.insert(id, (wrong.trim_end(), right.trim_end()));
        assert!(old.is_none(), "{id} has two examples");
    }
    out
}

/// The codes that `check` and `review --requirements` give for a model. `lint` and the audit of
/// products pass on a code that stands in the message.
fn codes_of(source: &str) -> BTreeSet<String> {
    let of = |d: &MicroDiagnostic| {
        let inner = codes::leading(&d.problem).map(|c| c.id.to_string());
        [Some(d.code.clone()), inner].into_iter().flatten()
    };
    let checked = MicroSession::new().apply_patch(source, false).diagnostics;
    let reviewed = review_requirements(source).findings;
    let found = checked.iter().chain(reviewed.iter().map(|f| &f.diagnostic));
    found.flat_map(of).collect()
}

#[test]
fn each_example_gives_its_code_and_its_repair_does_not() {
    let mut wrong_ones = String::new();
    for (id, (wrong, right)) in examples() {
        assert!(codes::find(id).is_some(), "{id} is not a code");
        let said = codes_of(wrong);
        if !said.contains(id) {
            let _ = writeln!(wrong_ones, "{id}: the wrong model gives {said:?}");
        }
        let said = codes_of(right);
        if said.contains(id) {
            let _ = writeln!(wrong_ones, "{id}: the repaired model gives it too");
        }
    }
    assert!(wrong_ones.is_empty(), "\n{wrong_ones}");
}

#[test]
fn a_code_without_an_example_is_listed() {
    let examples = examples();
    let all = codes::all().map(|c| c.id);
    let without: Vec<_> = all.filter(|id| !examples.contains_key(id)).collect();
    assert_eq!(
        without, WITHOUT,
        "write an example, or take it off the list"
    );
}

fn page() -> String {
    let examples = examples();
    let mut out = String::from(
        "# The codes of the findings\n\n\
         Written from `crates/sysml-ir/src/codes.rs` and `crates/sysml-micro/tests/fixtures/codes.txt`; \
         `UPDATE_DOCS=1 cargo test -p sysml-micro --test codes` writes it again.\n\
         `rsysdsl explain <code>` prints one entry.\n",
    );
    for group in GROUPS {
        let _ = write!(out, "\n## {}\n", group.name);
        for c in group.codes {
            let _ = write!(out, "\n### `{}`\n\n{}\n\nfix: {}\n", c.id, c.meaning, c.fix);
            if let Some((wrong, right)) = examples.get(c.id) {
                let _ = write!(
                    out,
                    "\nWrong:\n\n```msysml\n{wrong}\n```\n\nRight:\n\n```msysml\n{right}\n```\n"
                );
            }
        }
    }
    out
}

#[test]
fn the_page_of_the_codes_is_up_to_date() {
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(PAGE, page()).unwrap();
    }
    let written = std::fs::read_to_string(PAGE).unwrap_or_default();
    assert_eq!(written, page(), "run with UPDATE_DOCS=1");
}
