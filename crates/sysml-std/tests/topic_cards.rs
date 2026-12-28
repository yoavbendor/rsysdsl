//! The guide a small model reads: the example of the short guide and of each topic page compiles,
//! is what the page shows, and passes the strict audit. Every page stays short.

use std::path::Path;

use sysml_dsl::ir::Package;

/// A page may have this many bytes: about 1,500 tokens.
const LIMIT: usize = 6000;

struct Page {
    name: &'static str,
    text: &'static str,
    example: &'static str,
    packages: fn() -> Vec<Package>,
}

macro_rules! guide {
    ($name:literal) => {
        include_str!(concat!(
            "../../../.agents/skills/rsysdsl-modeling/",
            $name,
            ".md"
        ))
    };
}

/// Topic pages, each with the packages of its example.
macro_rules! pages {
    ($($name:literal, $module:ident: $($package:ident)+;)*) => {
        $(pub mod $module {
            use sysml_dsl::prelude::*;
            include!(concat!("topic_cards/", stringify!($module), ".rs"));
        })*

        const PAGES: &[Page] = &[$(Page {
            name: $name,
            text: guide!($name),
            example: include_str!(concat!("topic_cards/", stringify!($module), ".rs")),
            packages: || vec![$($module::$package::sysml_package()),+],
        }),*];
    };
}

pages! {
    "MINI_SKILL", short_guide: types requirements subsystems context;
    "topics/behaviour", behaviour: pump_behaviour;
    "topics/communication", communication: heater_signals;
    "topics/mechanics", mechanics: winch_mechanics;
    "topics/power", power: cooler_power;
    "topics/requirements", requirements: door_requirements;
    "topics/safety", safety: heater_safety;
    "topics/simulation", simulation: tank_run;
    "topics/software", software: robot_software;
    "topics/structure", structure: fan_structure;
}

/// The folder of the guide.
const GUIDE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../.agents/skills/rsysdsl-modeling"
);

/// Pages without an example of their own.
const TABLES: &[(&str, &str)] = &[
    ("SKILL", guide!("SKILL")),
    ("../../../AGENTS", guide!("../../../AGENTS")),
    ("topics/fixes", guide!("topics/fixes")),
    ("topics/product-lines", guide!("topics/product-lines")),
];

#[test]
fn a_page_shows_its_example() {
    for page in PAGES {
        let block = format!("```rust\n{}```", page.example);
        assert!(page.text.contains(&block), "{}.md differs", page.name);
    }
}

#[test]
fn the_examples_pass_the_strict_audit() {
    for page in PAGES {
        let mut packages = sysml_std::std_packages();
        packages.push(sysml_emit::iso26262_metadata_package());
        packages.extend((page.packages)());
        let model = sysml_dsl::ir::Model::new(packages);
        let audit = sysml_analyze::audit_model_with_stdlib(page.name, &model, None, None, true);
        assert!(
            audit.ok && audit.validation_warnings == 0,
            "{}: {audit:#?}",
            page.name
        );
        let lint = sysml_analyze::lint_model(page.name, &model);
        assert!(lint.clean, "{}: {lint:#?}", page.name);
    }
}

/// `flow` is a word of SysML: the constraint still means the attribute.
#[test]
fn a_pump_that_delivers_too_little_fails() {
    use sysml_dsl::ir::PackageMember::PartDef;
    let mut subsystems = short_guide::subsystems::sysml_package();
    for member in &mut subsystems.members {
        if let PartDef(pump) = member {
            for a in pump
                .attributes
                .iter_mut()
                .filter(|a| a.name.as_deref() == Some("ratedFlow"))
            {
                a.value = Some("1.5".into());
            }
        }
    }
    let model = sysml_dsl::ir::Model::new(vec![
        short_guide::types::sysml_package(),
        short_guide::requirements::sysml_package(),
        subsystems,
        short_guide::context::sysml_package(),
    ]);
    assert!(sysml_emit::emit_model(&model).contains("'flow' >= minFlow"));
    let audit = sysml_analyze::audit_model_with_stdlib("pump", &model, None, None, true);
    let rules: Vec<_> = audit.findings.iter().map(|f| f.rule.clone()).collect();
    assert_eq!(rules, ["requirement-fails"], "{audit:#?}");
}

#[test]
fn every_page_is_short_and_in_the_table_of_the_short_guide() {
    let texts = PAGES.iter().map(|page| (page.name, page.text));
    let all: Vec<_> = texts.chain(TABLES.iter().copied()).collect();
    for (name, text) in &all {
        assert!(text.len() <= LIMIT, "{name}.md has {} bytes", text.len());
        let linked = guide!("MINI_SKILL").contains(&format!("({name}.md)"));
        let is_topic = name.starts_with("topics/");
        assert!(linked || !is_topic, "{name}.md is not listed");
    }
    let topics = all.iter().filter(|(name, _)| name.starts_with("topics/"));
    let files = std::fs::read_dir(Path::new(GUIDE).join("topics")).unwrap();
    assert_eq!(
        files.count(),
        topics.count(),
        "a topic page is not in this test"
    );
}

/// The files that the Markdown file at `path` links to and that are not there.
fn broken_links(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let folder = path.parent().unwrap();
    let targets = text.split("](").skip(1).filter_map(|t| t.split(')').next());
    let files = targets.filter(|t| !t.contains("://") && !t.starts_with('#') && !t.contains(' '));
    files
        .filter(|t| !folder.join(t.split('#').next().unwrap()).exists())
        .map(|t| format!("{}: {t}", path.display()))
        .collect()
}

#[test]
fn every_link_of_the_guide_leads_somewhere() {
    let guide = Path::new(GUIDE);
    let mut broken = broken_links(&guide.join("../../../AGENTS.md"));
    for folder in [".", "topics", "references", "lifecycle"] {
        let files = std::fs::read_dir(guide.join(folder)).unwrap();
        let files = files.map(|f| f.unwrap().path());
        for file in files.filter(|f| f.extension().is_some_and(|e| e == "md")) {
            broken.extend(broken_links(&file));
        }
    }
    assert_eq!(broken, Vec::<String>::new());
}
