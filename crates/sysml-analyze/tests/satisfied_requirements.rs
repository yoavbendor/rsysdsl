//! Which requirements the audit calls satisfied: every way to write `satisfy`, and every way to name
//! the requirement. A wrong answer here is a requirement that nobody works on and nobody misses.

/// `body` in a package beside `Reqs` and `Other`.
fn source(body: &str) -> String {
    format!(
        "package Reqs {{
    requirement def <'R-1'> Mass;
    requirement def Power;
    package Deep {{ requirement def Noise; }}
}}
package Other {{
    requirement def Power;
}}
package Design {{
{body}
}}"
    )
}

/// The names of the requirements that nothing satisfies.
fn orphans(body: &str) -> Vec<String> {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &source(body));
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let report = sysml_analyze::audit_model("m", &lifted.model, None);
    // `R-1 (Mass)`: the name is what is in the parentheses.
    let name = |r: &String| {
        r.split_once(" (")
            .unwrap()
            .1
            .trim_end_matches(')')
            .to_string()
    };
    let mut found: Vec<_> = report.orphan_requirements.iter().map(name).collect();
    found.sort();
    found
}

/// All four, less those in `satisfied`.
fn all_but(satisfied: &[&str]) -> Vec<String> {
    let all = ["Mass", "Noise", "Other::Power", "Reqs::Power"];
    all.iter()
        .filter(|r| !satisfied.contains(r))
        .map(|r| r.to_string())
        .collect()
}

/// Which of two is meant is never guessed.
#[test]
fn a_name_that_two_requirements_have_is_an_error() {
    let lifted = sysml_lift::lift_sysml_source(
        "m.sysml",
        &source("part def P { satisfy requirement : Power; }"),
    );
    assert_eq!(lifted.parse_errors.len(), 1);
    assert!(lifted.parse_errors[0].contains("`Other::Power` or `Reqs::Power`"));
}

#[test]
fn every_place_of_a_satisfy_counts() {
    assert_eq!(orphans("part def P;"), all_but(&[]));
    for body in [
        "part def P { satisfy requirement : Reqs::Mass; }",
        "part p { satisfy requirement : Reqs::Mass; }",
        "part p { part q { satisfy requirement : Reqs::Mass; } }",
        "part def P { part q { part r { satisfy requirement : Reqs::Mass; } } }",
        "part def P; part p : P; satisfy Reqs::Mass by p;",
        "part def P { satisfy requirement mine : Reqs::Mass; }",
        // Of a usage: the definition it is typed by.
        "requirement mass : Reqs::Mass; part def P { satisfy mass; }",
        "part def P { requirement mass : Reqs::Mass; satisfy mass; }",
        "part p { requirement mass : Reqs::Mass; satisfy mass; }",
        "requirement whole { requirement mass : Reqs::Mass; } part def P { satisfy mass; }",
    ] {
        assert_eq!(orphans(body), all_but(&["Mass"]), "{body}");
    }
    // A usage alone satisfies nothing.
    assert_eq!(
        orphans("part p { requirement mass : Reqs::Mass; }"),
        all_but(&[])
    );
}

#[test]
fn a_name_means_what_its_scope_makes_of_it() {
    for (name, imports, found) in [
        // By short name, and by the end of a qualified name.
        ("'R-1'", "private import Reqs::*;", "Mass"),
        ("'R-1'", "", "Mass"),
        ("Reqs::Deep::Noise", "", "Noise"),
        ("Deep::Noise", "", "Noise"),
        ("Reqs::Power", "", "Reqs::Power"),
        ("Other::Power", "", "Other::Power"),
        // Each kind of import.
        ("Power", "private import Reqs::*;", "Reqs::Power"),
        ("Power", "private import Other::Power;", "Other::Power"),
        ("Noise", "private import Reqs::**;", "Noise"),
        ("Power", "private import Reqs::**;", "Reqs::Power"),
        // Unique in the whole model.
        ("Mass", "", "Mass"),
        ("Reqs::Noise", "", ""),
        ("Weight", "private import Reqs::*;", ""),
    ] {
        let body = format!("{imports} part def P {{ satisfy requirement : {name}; }}");
        assert_eq!(
            orphans(&body),
            all_but(&[found]),
            "{name} after `{imports}`"
        );
    }
    // The nearest package first.
    let body = "requirement def Power; part def P { satisfy requirement : Power; }";
    let found = orphans(body);
    assert_eq!(found, ["Mass", "Noise", "Other::Power", "Reqs::Power"]);
}

/// Two packages each use a requirement by the name `limit`: which one is meant is up to the imports.
#[test]
fn requirements_in_use_that_share_a_name() {
    let orphans_of = |import: &str, name: &str| {
        let text = format!(
            "package A {{ requirement def Mass; requirement limit : Mass; requirement def Extra; requirement other : Extra; }}
             package B {{ requirement def Power; requirement limit : Power; package In {{ requirement def Noise; requirement hush : Noise; }} }}
             package C {{ package In {{ requirement def Cost; requirement hush : Cost; }} }}
             package Design {{ {import} part def P {{ satisfy {name}; }} }}"
        );
        let lifted = sysml_lift::lift_sysml_source("m.sysml", &text);
        let report = sysml_analyze::audit_model("m", &lifted.model, None);
        (report.orphan_requirements.join(" "), lifted.parse_errors)
    };
    for (import, name, satisfied) in [
        ("private import A::*;", "limit", "Mass"),
        ("private import B::*;", "limit", "Power"),
        ("private import A::limit;", "limit", "Mass"),
        ("private import B::limit;", "limit", "Power"),
        ("private import B::**;", "limit", "Power"),
        ("private import B::**;", "hush", "Noise"),
        ("private import C::**;", "hush", "Cost"),
        // An import that has nothing by that name does not count.
        (
            "private import A::other; private import B::*;",
            "limit",
            "Power",
        ),
        (
            "private import C::*; private import B::limit;",
            "limit",
            "Power",
        ),
        // Two could be meant: an error, and none is.
        ("", "limit", ""),
        ("private import A::other;", "limit", ""),
        ("private import B::*;", "hush", ""),
    ] {
        let all = ["Mass", "Extra", "Power", "Noise", "Cost"];
        let (orphans, errors) = orphans_of(import, name);
        let missing = all.iter().filter(|r| !orphans.contains(*r)).copied();
        let missing = missing.collect::<Vec<_>>().join(" ");
        assert_eq!(missing, satisfied, "{name} after `{import}`");
        assert_eq!(errors.is_empty(), !satisfied.is_empty(), "{errors:?}");
    }
}
