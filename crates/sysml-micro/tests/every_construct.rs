//! One model with every construct of `.msysml`, and the SysML that it is: nothing of it is lost.
//! After an intended change: `REGENERATE=1 cargo test -p sysml-micro --test every_construct`.

use sysml_ir::PackageMember;
use sysml_micro::MicroSession;

// `static`: a `const` can be in more than one place, and `words` counts from where it starts.
static MODEL: &str = include_str!("fixtures/every_construct.msysml");
const SYSML: &str = include_str!("fixtures/every_construct.sysml");

fn session(text: &str) -> MicroSession {
    let mut session = MicroSession::new();
    let report = session.apply_patch(text, false);
    assert!(report.ok, "{:#?}", report.diagnostics);
    session
}

/// The packages of the model, without the libraries that come with the tool.
fn own_sysml(text: &str) -> String {
    let all = session(text).emit_sysml();
    let at = |package: &str| all.find(package).unwrap();
    let own = at("library package Types")..at("library package SysmlStdBudget");
    all[own].trim_end().to_string() + "\n"
}

#[test]
fn every_construct_is_written_into_sysml() {
    let written = own_sysml(MODEL);
    if std::env::var_os("REGENERATE").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/every_construct.sysml"
        );
        std::fs::write(path, &written).unwrap();
        return;
    }
    let (new, old): (Vec<_>, Vec<_>) = (written.lines().collect(), SYSML.lines().collect());
    for (at, (new, old)) in new.iter().zip(&old).enumerate() {
        assert_eq!(new, old, "line {} of every_construct.sysml", at + 1);
    }
    assert_eq!(new.len(), old.len());
}

#[test]
fn what_is_written_is_sysml() {
    let report = MicroSession::new().apply_patch(MODEL, true);
    let errors = report.diagnostics.iter();
    let errors: Vec<_> = errors
        .filter(|d| d.severity == sysml_ir::Severity::Error)
        .map(|d| &d.problem)
        // The model says itself that it does not meet this one.
        .filter(|p| !p.contains("and the design says so: `not satisfy`"))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

/// `docs/MSYSML.md` writes a choice in this way, and in SysML it is `if a > b ? a else b`.
#[test]
fn a_choice_between_two_values_passes_the_whole_check() {
    let text = "pkg P { calc bigger(a: kg, b: kg) -> kg { if a > b then a else if b > 9.0 [kg] then a else b }
part A { attr m = 1.0 [kg] attr n = bigger(m, 2.0 [kg]) [kg] attr k = if m > n then m else n [kg] } }";
    let mut session = MicroSession::new();
    let report = session.apply_patch(text, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let sysml = session.emit_sysml();
    assert!(
        sysml.contains("= if a > b ? a else if b > 9.0 [kg] ? a else b;"),
        "{sysml}"
    );
    assert!(sysml.contains("if m > n ? m else n"), "{sysml}");
}

#[test]
fn the_model_has_the_units_of_a_calculation() {
    let session =
        session("pkg P { calc scaled(a: kg, b: 1) -> kg { a * b } calc bare(a: 1) { a } }");
    let calcs = &session.model().packages[0].members;
    let units = |at: usize| match &calcs[at] {
        PackageMember::CalcDef(c) => {
            let of = c.params.iter().map(|p| p.unit.as_deref());
            (of.collect::<Vec<_>>(), c.return_unit.as_deref())
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(units(0), (vec![Some("kg"), Some("1")], Some("kg")));
    assert_eq!(units(1), (vec![Some("1")], Some("1")));
}

/// The words of the model, without its notes: where each starts and ends.
fn words() -> Vec<(usize, usize)> {
    let place = |part: &str| part.as_ptr() as usize - MODEL.as_ptr() as usize;
    let code = |line: &'static str| line.split("//").next().unwrap_or(line);
    let words = MODEL.lines().flat_map(|line| {
        let words = code(line).split(|c: char| !c.is_alphanumeric() && c != '_');
        words.filter(|word| !word.is_empty())
    });
    words.map(|w| (place(w), place(w) + w.len())).collect()
}

/// Without any of its words, the model is refused or is another one: none is read and ignored.
#[test]
fn no_word_is_ignored() {
    let whole = own_sysml(MODEL);
    // `symmetric` is in no SysML, and a value is bound without `bind` too.
    let may_go = ["symmetric", "bind"];
    let ignored = |&(start, end): &(usize, usize)| {
        let word = &MODEL[start..end];
        let mut session = MicroSession::new();
        let text = format!("{}{}", &MODEL[..start], &MODEL[end..]);
        let is_accepted = session.apply_patch(&text, false).ok;
        let is_same = || session.emit_sysml().contains(whole.trim_end());
        let line = MODEL[..start].lines().count();
        (is_accepted && is_same() && !may_go.contains(&word)).then(|| format!("{line}: {word}"))
    };
    let words = words();
    assert!(words.len() > 800, "{}", words.len());
    let halves = words.split_at(words.len() / 2);
    let found: Vec<String> = std::thread::scope(|scope| {
        let first = scope.spawn(|| halves.0.iter().filter_map(ignored).collect::<Vec<_>>());
        let mut all: Vec<_> = halves.1.iter().filter_map(ignored).collect();
        all.extend(first.join().unwrap());
        all
    });
    assert_eq!(found, Vec::<String>::new());
}
