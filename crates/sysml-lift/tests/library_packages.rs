//! The metadata that we write is defined in small library packages. The writer adds each one that a
//! model needs, once: a missing one makes the text invalid, and so does a second one.

use sysml_ir::{Model, Package};

const LIBRARIES: [&str; 6] = [
    "SysmlStdBudget",
    "SysmlStdProductLine",
    "SysmlStdUnits",
    "LawMetadata",
    "CustomUnitMetadata",
    "TbdMetadata",
];

fn model(body: &str) -> Model {
    let source =
        format!("package P {{ private import SI::*; private import ScalarValues::*; {body} }}");
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &source);
    assert_eq!(lifted.parse_errors, Vec::<String>::new(), "{body}");
    lifted.model
}

/// The library packages in `text`, in their order.
fn libraries(text: &str) -> Vec<&str> {
    let packages = text
        .lines()
        .filter_map(|l| l.strip_prefix("library package "));
    packages.map(|l| l.trim_end_matches([' ', '{'])).collect()
}

fn names(packages: &[(String, String)]) -> Vec<&str> {
    packages.iter().map(|(name, _)| name.as_str()).collect()
}

#[test]
fn a_model_gets_the_libraries_it_uses() {
    let budget = r#"@SysmlStdBudget::BudgetRole { role = "mass"; }"#;
    let line = r#"@SysmlStdProductLine::PlElement { role = "module"; }"#;
    let unit = r#"@SysmlStdUnits::Unit { symbol = "kg"; }"#;
    let law = r#"calc c { @LawMetadata::RateOf { feature = "a"; } return : Real; 2.0 }"#;
    let custom = r#"@TbdMetadata::TBD { category = "custom_unit"; reason = "r"; }"#;
    let tbd = r#"@TbdMetadata::TBD { category = "value"; reason = "r"; }"#;
    let cases = [
        (String::new(), vec![]),
        (
            format!("part def D {{ attribute a : Real = 1.0 {{ {budget} }} }}"),
            vec!["SysmlStdBudget"],
        ),
        (
            format!("part def D {{ {line} }}"),
            vec!["SysmlStdProductLine"],
        ),
        (
            format!("part def D {{ attribute a : Real {{ {unit} }} }}"),
            vec!["SysmlStdUnits"],
        ),
        (
            format!("part def D {{ attribute a : Real; }} {law}"),
            vec!["LawMetadata"],
        ),
        (
            format!("part def D {{ attribute a : Real {{ {tbd} }} }}"),
            vec!["TbdMetadata"],
        ),
        (
            format!("part def D {{ attribute a : Real = 1.0 [blip] {{ {custom} }} }}"),
            vec!["CustomUnitMetadata", "TbdMetadata"],
        ),
        (
            format!("part def D {{ {line} attribute a : Real {{ {budget} {unit} }} }}"),
            vec!["SysmlStdBudget", "SysmlStdProductLine", "SysmlStdUnits"],
        ),
    ];
    for (body, expected) in cases {
        let model = model(&body);
        let text = sysml_emit::emit_model(&model);
        assert_eq!(libraries(&text), expected, "{body}\n{text}");

        // The same, a file for each package.
        let split = sysml_emit::emit_packages_separately(&model);
        assert_eq!(
            names(&split),
            [vec!["P"], expected.clone()].concat(),
            "{body}"
        );
        let texts: Vec<_> = split.into_iter().map(|(_, text)| text).collect();
        assert_eq!(texts.join("\n"), text);

        // The libraries of `sysml-std` in a second file.
        let (own, std) = sysml_emit::emit_model_split_std(&model);
        let (of_std, of_own): (Vec<&str>, Vec<&str>) = expected
            .iter()
            .partition(|name| name.starts_with("SysmlStd"));
        assert_eq!(libraries(&own), of_own, "{body}");
        assert_eq!(libraries(&std), of_std, "{body}");
    }
}

/// A model that has them already, as when its text is read again.
#[test]
fn a_library_is_not_added_twice() {
    let empty = |name: &&str| Package {
        name: name.to_string(),
        is_library: true,
        ..Package::default()
    };
    let libraries_of = |body: &str| {
        let mut model = model(body);
        model.packages.extend(LIBRARIES.iter().map(empty));
        let (_, std) = sysml_emit::emit_model_split_std(&model);
        (
            sysml_emit::emit_model(&model),
            sysml_emit::emit_packages_separately(&model),
            std,
        )
    };
    let (text, split, std) = libraries_of(
        r#"part def D {
            @SysmlStdProductLine::PlElement { role = "module"; }
            attribute a : Real { @SysmlStdBudget::BudgetRole { role = "mass"; } @SysmlStdUnits::Unit { symbol = "kg"; } }
            attribute b : Real = 1.0 [blip] { @TbdMetadata::TBD { category = "custom_unit"; reason = "r"; } }
        }
        calc c { @LawMetadata::RateOf { feature = "a"; } return : Real; 2.0 }"#,
    );
    assert_eq!(libraries(&text), LIBRARIES);
    assert_eq!(names(&split)[1..], LIBRARIES);
    assert_eq!(libraries(&std), &LIBRARIES[..3]);
}
