//! What to do about a compiler error, in one line. The advice that the error itself gives comes
//! first; the table is for errors that only say what is wrong.

/// An error of the compiler, as cargo's JSON gives it.
pub struct CompilerError<'a> {
    pub message: &'a str,
    /// The notes and help below the message.
    pub notes: Vec<&'a str>,
    /// The words at the marked places, such as "expected `&Port`, found `&Conjugated<Port>`".
    pub labels: Vec<&'a str>,
    /// The marked line of the model.
    pub code: Option<&'a str>,
}

/// Words of an error, all of which must be there, and the advice for it. The first match counts.
/// The source line is not searched: what the modeler wrote there says nothing about the error.
const ADVICE: &[(&[&str], &str)] = &[
    (&["expected `&Conjugated<", "found `&Conjugated<"], "both ends of #[sysml::connect] must use the same port type (one `MyPort`, one `Conjugated<MyPort>`)"),
    (&["expected `&Conjugated<", "found `&"], "the receiving port field must be `Conjugated<YourPort>`, or swap `from` and `to` in #[sysml::connect]"),
    (&["expected `&", "found `&Conjugated<"], "in #[sysml::connect], `from` is the plain port and `to` the `Conjugated<Port>`: swap them, or change the port type of a field"),
    (&["AsilDecomposable"], "use a valid ISO 26262 ASIL split: AsilD -> (B,B)|(C,A)|(D,QM), AsilC -> (B,A)|(C,QM), AsilB -> (A,A)|(B,QM)"),
    (&["IndependentFrom"], "add #[sysml::independent(PartA, PartB)] on the parent assembly struct"),
    (&["Specializes<"], "add #[sysml::specializes(Base)] on the subtype struct (for #[sysml::variation(of = Base)] on every member; for `adapt`, name a variant of that module)"),
    (&["PortConnectable<"], "both ends of an interface or connection must use the SAME port type: `pub src: MyPort` and `pub dst: Conjugated<MyPort>`"),
    (&["SysmlItemCore"], "a field marked #[sysml::out_item] or #[sysml::in_item] must be a #[sysml::item] struct, never Quantity<f64> or f64"),
    (&["SysmlPartCore"], "the type named here must be a struct with #[sysml::part]"),
    (&["SysmlActionCore"], "the type named here must be a struct or fn with #[sysml::action]"),
    (&["PlModule"], "a part of a product core or feature must be a struct with #[sysml::module]"),
    (&["PlFeature", "::Core"], "a product may only select features of its own core: `#[sysml::feature(core = ...)]` must name the core of the product"),
    (&["__sysml_calc_marker_"], "a formula may only call functions with #[sysml::calc]: add it to the function called here, inside a #[sysml::package]"),
    (&["__sysml_action_marker_"], "a state machine may only run functions with #[sysml::action]: add it to the function named here, inside a #[sysml::package]"),
    (&["OneCable"], "a port takes one cable: give the second link in `links` another port, and add that port to the node in `nodes`"),
    (&["requirement ID mismatch"], "copy the `id` of the requirement into #[sysml::satisfy(req = ..., id = \"...\")] exactly"),
    (&["duplicate requirement id"], "give each requirement its own `id`, or delete the second copy"),
    (&["must declare two `end` port fields"], "every concrete #[sysml::interface] must have EXACTLY two #[sysml::end] fields (`src: MyPort` and `dst: Conjugated<MyPort>`); a subsystem is a part, not an interface"),
    (&["dimension mismatch"], "use values of the same dimension on both sides: compare or add W with W, s with s; correct a wrong `unit`, or multiply by the missing quantity"),
    (&["unannotated `"], "add #[sysml::item], #[sysml::port], #[sysml::interface], #[sysml::part], #[sysml::requirement] or #[sysml::state] to the struct or enum"),
    (&["forbidden inside `#[sysml::package]`"], "take the raw `fn`, `impl` or `static` out of the package; a pure formula may stay as #[sysml::calc] pub fn"),
    (&["expected identifier or integer"], "a field name must follow the dot; words of Rust such as `in` or `type` cannot be field names, so rename the field where it is declared and here"),
    (&["found keyword `"], "this word belongs to Rust and cannot be a name: use another one, such as `inlet` for `in` or `kind` for `type`"),
    (&["no field `"], "use the exact name of a field that this struct declares (snake_case), or add the field to the struct"),
    (&["no variant", "found for enum"], "add the state or value to the enum, or use one that it has"),
    (&["cannot find type `", "` in module `"], "use a name that the network declares (its `nodes`, their ports in [..], `streams` or `rules`), or declare this one there"),
    (&["cannot find type `", "` in this scope"], "define it, or import it from its layer: `use super::<layer>::*;` for Rust and #[sysml::import(\"<Package>::*\")] for SysML. If its definition has an error of its own, correct that first"),
    (&["cannot find value `", "` in this scope"], "define it, or import it from its layer: `use super::<layer>::*;`"),
    (&["mismatched types", "expected `Seconds`"], "give a time with its unit: `ms(5.0)`, `us(1.0)` or `Seconds(0.5)`"),
    (&["mismatched types", "expected `BitsPerSecond`"], "give a rate with its unit: `gbps(1.0)` or `mbps(100.0)`"),
    (&["mismatched types", "expected `&Quantity`"], "both sides must be a `Quantity<f64>` attribute; do not mix it with a bool, a String or a plain number"),
    (&["`redefines` target"], "use the name that the parent declares, or drop `redefines` if this is a new attribute, part or port"),
    (&["inherits no `end` ports"], "add the two ends: #[sysml::end] pub src: MyPort and #[sysml::end] pub dst: Conjugated<MyPort>"),
    (&["has no attribute `", "` to set"], "use the name of an attribute that this type has, or add the attribute to the type"),
    (&["selects product feature", "`excludes(...)`"], "take one of the two features out of `features(...)` of this product"),
    (&["no cable is connected to port"], "add the cable of this port to `links`, such as `cable: ecu.eth <-> sw.p2 {}`"),
    (&["declares another unit than its type has"], "delete `unit = ...` here: the type of the field already has one"),
];

/// A word after `#[sysml::` that is none of its attributes. The compiler calls `enum` a keyword and
/// the others an unresolved import, neither of which tells what to write.
fn unknown_attribute(error: &CompilerError) -> Option<String> {
    let word = error.code?.trim_start().strip_prefix("#[sysml::")?;
    let word = word
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let about_the_word = [
        "found keyword `",
        "expected path segment",
        "cannot find attribute",
    ];
    if !about_the_word.iter().any(|w| error.message.contains(w)) {
        return None;
    }
    Some(match word {
        "enum" => "write #[sysml::enum_def] above an enum of values, #[sysml::state] above the states of a part".into(),
        _ => format!("there is no #[sysml::{word}]: use an attribute of the guide, such as part, port, item, interface, requirement, state, action, calc, enum_def"),
    })
}

/// For an error that says itself what is wrong, with nothing to add.
const AS_IT_SAYS: &str = "change the marked code as the message says; `cargo check` shows the whole error, and references/ERRORS.md the usual causes";

/// Notes that explain how the compiler works, not what to do.
const NO_ADVICE: &[&str] = &[
    "is not implemented for",
    "following other types implement",
    "required by",
    "required for",
    "this error originates",
    "expected reference",
    "defined here",
    "evaluation of",
    "inside `",
    "erroneous constant",
    "the failure occurred",
    "run with",
    "for more information",
];

/// What is wrong, and what to do about it.
pub fn problem_and_fix(error: &CompilerError) -> (String, String) {
    let (problem, own_help) = match error.message.split_once("help: ") {
        Some((problem, help)) => (problem.trim_end(), Some(one_line(help))),
        None => (error.message, None),
    };
    let fix = own_help
        .or_else(|| unknown_attribute(error))
        .or_else(|| from_table(error))
        .or_else(|| from_notes(error))
        .unwrap_or_else(|| AS_IT_SAYS.into());
    (with_types(problem, &error.labels), format!("fix: {fix}"))
}

/// "mismatched types" alone does not say which.
fn with_types(problem: &str, labels: &[&str]) -> String {
    let types = labels.iter().find(|l| l.contains("expected `"));
    match types.filter(|_| problem == "mismatched types") {
        Some(types) => format!("{problem}: {}", one_line(types)),
        None => problem.into(),
    }
}

fn from_table(error: &CompilerError) -> Option<String> {
    let words = [&[error.message][..], &error.labels].concat().join("\n");
    let fits = |needed: &[&str]| needed.iter().all(|w| words.contains(w));
    let advice = ADVICE.iter().find(|(needed, _)| fits(needed));
    advice.map(|(_, advice)| advice.to_string())
}

fn from_notes(error: &CompilerError) -> Option<String> {
    let mut notes = error.notes.iter();
    let note = notes.find(|n| !NO_ADVICE.iter().any(|words| n.contains(words)))?;
    Some(one_line(note))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(message: &str, labels: &[&str], notes: &[&str]) -> String {
        let (labels, notes) = (labels.to_vec(), notes.to_vec());
        let error = CompilerError {
            message,
            notes,
            labels,
            code: None,
        };
        problem_and_fix(&error).1
    }

    #[test]
    fn the_help_of_the_error_itself_is_the_fix() {
        let error = CompilerError {
            message: "attribute `p` has both `tbd_value` and `default`\nhelp: remove `default = ...`,\n   or remove `tbd_value`",
            notes: vec![],
            labels: vec![],
            code: None,
        };
        let (problem, fix) = problem_and_fix(&error);
        assert_eq!(problem, "attribute `p` has both `tbd_value` and `default`");
        assert_eq!(fix, "fix: remove `default = ...`, or remove `tbd_value`");
    }

    #[test]
    fn ports_that_do_not_fit() {
        let ports = |label| fix("mismatched types", &[label], &[]);
        let polarity = ports("expected `&Conjugated<ThermalPort>`, found `&ThermalPort`");
        assert!(polarity.contains("Conjugated<YourPort>"), "{polarity}");
        let two_types = ports("expected `&Conjugated<PortA>`, found `&Conjugated<PortB>`");
        assert!(two_types.contains("same port type"), "{two_types}");
        let swapped = ports("expected `&PortA`, found `&Conjugated<PortA>`");
        assert!(swapped.contains("swap them"), "{swapped}");
    }

    #[test]
    fn a_note_is_the_fix_when_nothing_else_is() {
        let notes = [
            "the trait `Fits` is not implemented for `f64`",
            "write `x.floor() as u32`",
        ];
        let of = |notes| {
            fix(
                "a cast from `f64` to `u32` can change the number",
                &[],
                notes,
            )
        };
        assert_eq!(of(&notes), "fix: write `x.floor() as u32`");
        assert!(of(&notes[..1]).contains("as the message says"));
    }

    /// The first error in what the compiler printed for a wrong model of a test.
    fn advice_on_printed(text: &str) -> String {
        let first = text.split("\n\nerror").next().unwrap();
        let (head, body) = first.split_once("--> ").unwrap_or((first, ""));
        let message = head.split_once(": ").map_or(head, |(_, m)| m).trim();
        let help_of_its_own = |l: &&str| l.starts_with("help: ") || l.starts_with("note: ");
        let lines = body
            .lines()
            .map(|l| l.trim_start_matches([' ', '|', '=', '^', '-']));
        let is_label = |l: &&str| l.contains("expected `") || l.contains("found for this");
        let notes = lines.clone().filter(help_of_its_own).map(|l| &l[6..]);
        let labels = lines.filter(is_label).collect();
        let error = CompilerError {
            message,
            notes: notes.collect(),
            labels,
            code: None,
        };
        problem_and_fix(&error).1
    }

    /// Every wrong model that the libraries must refuse, with the advice for it. After a change:
    /// `UPDATE_DOCS=1 cargo test -p sysml-cli advice`, and read the difference: does each line tell
    /// what to do about that mistake?
    #[test]
    fn advice_for_every_wrong_model_of_the_tests() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut lines = Vec::new();
        for library in ["sysml-dsl", "sysml-net"] {
            for entry in std::fs::read_dir(crates.join(library).join("tests/ui")).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|e| e == "stderr") {
                    let advice = advice_on_printed(&std::fs::read_to_string(&path).unwrap());
                    let name = path.file_stem().unwrap().to_str().unwrap();
                    lines.push(format!("{name}\n    {advice}\n"));
                }
            }
        }
        lines.sort();
        let recorded = crates.join("sysml-cli/tests/compiler_advice.txt");
        if std::env::var_os("UPDATE_DOCS").is_some() {
            std::fs::write(&recorded, lines.concat()).unwrap();
        }
        let recorded = std::fs::read_to_string(&recorded).unwrap_or_default();
        assert!(
            recorded == lines.concat(),
            "the advice changed: see the comment of this test"
        );
    }

    #[test]
    fn a_misspelt_attribute_is_not_a_bad_name() {
        let of = |code| {
            let message = "expected identifier, found keyword `enum`";
            let (notes, labels) = (vec![], vec![]);
            let error = CompilerError {
                message,
                notes,
                labels,
                code: Some(code),
            };
            problem_and_fix(&error).1
        };
        assert!(of("#[sysml::enum]").contains("#[sysml::enum_def]"));
        assert!(of("pub enum: f64,").contains("cannot be a name"));
        let message = "cannot find attribute `block` in crate `sysml`";
        let (notes, labels) = (vec![], vec![]);
        let error = CompilerError {
            message,
            notes,
            labels,
            code: Some("#[sysml::block]"),
        };
        assert!(problem_and_fix(&error)
            .1
            .contains("there is no #[sysml::block]"));
    }
}
