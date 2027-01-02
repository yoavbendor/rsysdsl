//! Small mistakes that `model_mistakes.rs` found to be let through: a misspelled name, a line that is
//! there twice, one that is missing. Each with the right model beside it.

use sysml_analyze::Severity;
use sysml_micro::{MicroDiagnostic, MicroReport, MicroSession};

fn check(src: &str) -> MicroReport {
    MicroSession::new().apply_patch(src, false)
}

/// One of each kind of definition, and `body`.
fn with_pump(body: &str) -> String {
    format!(
        "pkg P {{
          item Water {{}}
          enum Level {{ low; high }}
          port Pipe {{ out water : Water }}
          interface Hose {{ end source : Pipe; end sink : ~Pipe }}
          part Motor {{ attr power = 5.0 [W] }}
          part Pump {{ part motor : Motor; port outlet : Pipe }}
          part Tank {{ port inlet : ~Pipe }}
          action Run(p: &mut Pump) {{ step fill }}
          req Weak \"R\" on Motor {{ attr actual = 0.0 [W]; attr limit = 9.0 [W]; require actual <= limit }}
          {body} }}"
    )
}

fn found(src: &str, code: &str) -> Vec<MicroDiagnostic> {
    let all = check(src).diagnostics.into_iter();
    all.filter(|d| d.code == code).collect()
}

/// `wrong` gives one `code` that says `words`, and `right` nothing at all.
fn told(code: &str, right: &str, wrong: &str, words: &str) {
    let clean = check(&with_pump(right));
    assert!(
        clean.diagnostics.is_empty(),
        "{right}\n{:#?}",
        clean.diagnostics
    );
    let src = with_pump(wrong);
    let found = found(&src, code);
    assert_eq!(found.len(), 1, "{wrong}\n{:#?}", check(&src).diagnostics);
    let said = format!(
        "{}: {} | {}",
        found[0].element, found[0].problem, found[0].fix
    );
    assert!(said.contains(words), "{said}");
    let is_error = found[0].severity == Severity::Error;
    assert_eq!(check(&src).ok, !is_error);
}

#[test]
fn a_name_that_is_nowhere_is_refused() {
    let told = |right: &str, wrong: &str, words: &str| told("unknown_name", right, wrong, words);
    told(
        "port Tap { out water : Water }",
        "port Tap { out water : Watr }",
        "P::Tap: `water` carries `Watr`, but no `item` has that name | did you mean `Water`?",
    );
    told(
        "port Tap { out water : Real }",
        "port Tap { out water : Pump2Water }",
        "declare `item Pump2Water`, or correct the name",
    );
    told(
        "interface Tube { end a : Pipe; end b : ~Pipe }",
        "interface Tube { end a : Pipe; end b : ~Pip }",
        "the end `b` is a `Pip`, but no `port` has that name | did you mean `Pipe`?",
    );
    told(
        "interface Tube :> Hose {}",
        "interface Tube :> Pump {}",
        "`Pump`, which is declared as `part`, not `interface`",
    );
    told(
        "interface Tube { end a : Pipe; end b : ~Pipe }",
        "interface Tube { end a : Pipe }",
        "`Tube` has one end, and a connection has two",
    );
    told(
        "item Hot :> Water {}",
        "item Hot :> Watre {}",
        "it specializes `Watre`",
    );
    told(
        "part Unit { perform Run }",
        "part Unit { perform Rum }",
        "it performs `Rum`, but no `action` has that name | did you mean `Run`?",
    );
}

#[test]
fn a_state_names_what_there_is() {
    let state = |subject: &str, event: &str, exhibited: &str| {
        format!(
            "state Mode on {subject} {{ initial Off; mode Off; mode On; on {event} from Off -> On }}
             part Unit :> Pump {{ exhibit {exhibited} }}"
        )
    };
    let right = state("Pump", "Water", "Mode");
    let told = |wrong: &str, words: &str| told("unknown_name", &right, wrong, words);
    told(
        &state("Pump", "Watr", "Mode"),
        "P::Mode: it waits for `Watr`",
    );
    told(
        &state("Pump", "Pump", "Mode"),
        "declared as `part`, not `item`",
    );
    let wrong = found(&with_pump(&state("Pumb", "Water", "Mode")), "unknown_name");
    assert!(wrong
        .iter()
        .any(|d| d.problem.contains("it is a state of `Pumb`")));
    let wrong = found(&with_pump(&state("Pump", "Water", "Mod")), "unknown_name");
    assert!(wrong
        .iter()
        .any(|d| d.problem.contains("it exhibits `Mod`")));
}

#[test]
fn what_satisfies_or_does_a_step_is_there() {
    let told = |right: &str, wrong: &str, words: &str| told("unknown_name", right, wrong, words);
    let satisfy = |by: &str| {
        format!("part Unit {{ part m : Motor; satisfy Weak id: \"R\" by {by} (bind actual = m.power) }}")
    };
    told(
        &satisfy("m"),
        &satisfy("mm"),
        "P::Unit: `Unit` has no part `mm` | did you mean `m`?",
    );
    told(
        &satisfy("m"),
        &satisfy("wheel"),
        "declare `part wheel : ...` in `Unit`",
    );
    let by = |by: &str| {
        format!(
            "req Any \"A\" {{ attr actual = 0.0 [W]; require actual <= 9.0 [W] }}
              part Unit {{ part m : Motor; part p : Pump;
              satisfy Any id: \"A\" by {by} (bind actual = m.power) }}"
        )
    };
    crate::told(
        "value_of_another",
        &by("m"),
        &by("p"),
        "`p` satisfies `Any`, but `actual` is a value of `m` | write `by m`",
    );
    crate::told(
        "value_of_another",
        &by("Motor"),
        &by("Tank"),
        "`Tank` satisfies `Any`",
    );
    let allocate = |from: &str, to: &str| {
        format!("part Unit {{ part p : Pump; perform Run; allocate {from} -> {to} }}")
    };
    let right = allocate("Run.fill", "p.motor");
    told(
        &right,
        &allocate("Run.fil", "p.motor"),
        "has no step `fil` | did you mean `fill`?",
    );
    told(
        &right,
        &allocate("Run.empty", "p.motor"),
        "declare `step empty` in `Run`",
    );
    told(
        &right,
        &allocate("Run.fill", "p.motr"),
        "`Unit` has no part `p.motr`",
    );
    told(
        &right,
        &allocate("Run.fill", "Motor"),
        "`Unit` has no part `Motor`",
    );
    told(
        &allocate("Run", "p"),
        &allocate("Rum", "p"),
        "`Unit` has no part `Rum`",
    );
}

#[test]
fn an_import_is_of_a_package_and_brings_its_names() {
    let model = |import: &str, base: &str| {
        format!("pkg Drives {{ part Motor {{}} }} pkg Car {{ {import} part Big :> {base} {{}} }}")
    };
    for import in ["import Drives::*", "import Drives"] {
        let right = check(&model(import, "Motor"));
        assert!(right.diagnostics.is_empty(), "{:#?}", right.diagnostics);
    }
    assert!(check(&model("import SI::* import Drives::*", "Motor")).ok);
    assert!(check(&model("", "Drives::Motor")).ok);
    let unseen = found(&model("", "Motor"), "unknown_name");
    assert_eq!(unseen.len(), 1);
    assert!(unseen[0]
        .problem
        .contains("`Motor` is declared in `Drives`"));
    assert_eq!(unseen[0].fix, "add `import Drives::*`");
    let wrong = found(&model("import Drive::*", "Drives::Motor"), "unknown_name");
    assert_eq!(wrong[0].fix, "did you mean `import Drives::*`?");
    let wrong = found(
        &model("import Elsewhere::*", "Drives::Motor"),
        "unknown_name",
    );
    assert!(wrong[0].fix.contains("declare the package"));
    let wrong = found(
        &model("import Drives::Motor", "Drives::Motor"),
        "unknown_name",
    );
    assert_eq!(wrong[0].fix, "import the whole package: `import Drives::*`");
}

/// What is declared in a package of a package is known, and looked at.
#[test]
fn the_names_in_an_inner_package_are_checked() {
    let inner = |carried: &str| {
        let port = format!("port Tap {{ out one : {carried} }}");
        let item = "item Oil {} enum Kind { thin; thick } attrdef Mass { attr most = 1.0 [kg] }";
        check(&format!("pkg P {{ pkg Inner {{ {item} {port} }} }}"))
    };
    for declared in ["Oil", "Kind", "Mass"] {
        let report = inner(declared);
        assert!(report.ok, "{:#?}", report.diagnostics);
    }
    let report = inner("Oill");
    let [wrong] = &report.diagnostics[..] else {
        panic!("{:#?}", report.diagnostics);
    };
    assert_eq!(wrong.code, "unknown_name");
    assert_eq!(wrong.element, "P::Inner::Tap");
    assert_eq!(wrong.fix, "did you mean `Oil`?");
}

/// A `satisfy` finds its requirement in any package: the SysML text has the full name.
#[test]
fn a_requirement_needs_no_import() {
    let src = "pkg Limits { req Low \"L-1\" { attr t = 0.0 [kg]; require t <= 3.0 [kg] } }
        pkg Design { part P { attr m = 1.0 [kg]; satisfy Low id: \"L-1\" (bind t = m) } }";
    let report = MicroSession::new().apply_patch(src, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
}

/// A package of the user is checked, also one that is a `library`.
#[test]
fn a_library_of_the_user_is_checked_too() {
    let wrong = "library pkg Parts { port Tap { out water : Watr } }";
    assert_eq!(found(wrong, "unknown_name").len(), 1);
    assert!(
        !check("library pkg Parts { part A { attr m = 1.0 [kg]; attr n = m + 2.0 [s] [kg] } }").ok
    );
}

#[test]
fn a_line_is_there_once() {
    let twice = |before: &str, line: &str, after: &str, words: &str| {
        let right = format!("{before} {line}\n {after}");
        let wrong = format!("{before} {line}\n {line}\n {after}");
        told("written_twice", &right, &wrong, words);
    };
    let unit = "part Unit { part p : Pump; part t : Tank; ";
    let joined = "part Unit { part p : Pump; part t : Tank; connect p.outlet -> t.inlet via Hose; ";
    twice(
        unit,
        "connect p.outlet -> t.inlet via Hose",
        "}",
        "`connect p.outlet -> t.inlet` is written twice",
    );
    twice(joined, "perform Run", "}", "`perform Run`");
    let doing = format!("{joined} perform Run; ");
    twice(&doing, "allocate Run -> p", "}", "`allocate Run -> p`");
    twice(
        "part Unit :> Motor {",
        "satisfy Weak id: \"R\" (bind actual = power)",
        "}",
        "`satisfy Weak`",
    );
    twice(
        "part Unit",
        "@fmea(mode: \"stuck\", effect: \"hot\", s: 9, o: 2, d: 3)",
        "{}",
        "`@fmea(mode: stuck)`",
    );
    twice(
        "req Low \"L\" { attr a = 1.0 [W];",
        "require a <= 2.0 [W]",
        "}",
        "`require a <= 2.0 [W]`",
    );
    twice(
        "state Mode { initial Off; mode Off; mode On;",
        "on Water from Off -> On",
        "}",
        "`from Off -> On`",
    );
    twice(
        "action Stop(m: &mut Motor) {",
        "m.power = 0.0 [W]",
        "}",
        "`m.power = 0.0",
    );
    let again =
        "action Pulse(m: &mut Motor) { m.power = 0.0 [W]\n m.power = 1.0 [W]\n m.power = 0.0 [W] }";
    assert!(check(&with_pump(again)).ok, "off, on, off");
    let exhibit = "state Mode on Unit { initial Off; mode Off } part Unit { ";
    twice(exhibit, "exhibit Mode", "}", "`exhibit Mode`");
}

#[test]
fn what_is_inherited_is_not_declared_again() {
    let told = |right: &str, wrong: &str, words: &str| told("inherited_twice", right, wrong, words);
    told(
        "part Big :> Motor { attr :>> power = 9.0 [W] }",
        "part Big :> Motor { attr power = 9.0 [W] }",
        "P::Big::power: `Big` inherits `power` already, and declares another one | write `:>> power`",
    );
    told(
        "part Big :> Pump { part second : Motor }",
        "part Big :> Pump { part motor : Motor }",
        "P::Big::motor",
    );
}

/// `[1]` says that a number has no unit, which is as wrong as another unit.
#[test]
fn a_number_without_a_unit_is_no_power() {
    let told = |code: &str, right: &str, wrong: &str, words: &str| told(code, right, wrong, words);
    let limit = |unit: &str| {
        format!(
            "req Low \"L\" on Motor {{ attr a = 0.0 [W]; attr b = 9.0 {unit}; require a <= b }}"
        )
    };
    assert!(check(&with_pump(&limit("[W]"))).ok);
    assert!(!check(&with_pump(&limit("[1]"))).ok);
    assert!(!check(&with_pump("part Big :> Motor { attr :>> power = 9.0 [1] }")).ok);
    assert!(!check(&with_pump("part Heavy { attr mass = 9.0 [1] @role(mass) }")).ok);
    assert!(
        check(&with_pump(
            "part Heavy { attr mass = 9.0 [kg] @role(mass) }"
        ))
        .ok
    );
    told(
        "never_used",
        "calc f(a: W, b: W) -> W { a + b }",
        "calc f(a: W, b: W) -> W { a + a }",
        "P::f: the result does not depend on `b`",
    );
}

#[test]
fn a_tag_or_a_value_is_there_once_and_whole() {
    let refused = |body: &str, words: &str| {
        let report = check(&with_pump(body));
        let said = format!("{:#?}", report.diagnostics);
        assert!(!report.ok && said.contains(words), "{body}\n{said}");
    };
    let req =
        |tags: &str| format!("req Low \"L\" {tags} {{ attr a = 1.0 [W]; require a <= 2.0 [W] }}");
    for tag in [
        "@rationale(\"why\")",
        "@strength(required)",
        "@safety_goal(asil: AsilB, safe_state: \"off\", ftti_ms: 10)",
        "@tbd(\"later\")",
    ] {
        let once = check(&with_pump(&req(tag)));
        assert!(once.ok, "{tag} {:#?}", once.diagnostics);
        refused(&req(&format!("{tag} {tag}")), "is given twice");
    }
    refused(
        &req("@safety_goal(asil: AsilE, safe_state: \"off\")"),
        "unknown ASIL `AsilE`",
    );
    refused("part A { attr a = [W] }", "no value after `=`");
    refused("part A { attr a = \"x\" [W] }", "has no unit");
    refused(
        "state M { initial A; initial B; mode A; mode B }",
        "one `initial` mode",
    );
}

#[test]
fn what_makes_no_difference_is_told() {
    told(
        "never_used",
        "calc f(a: W) -> W { let b = a * 2.0; a + b }",
        "calc f(a: W) -> W { let b = a * 2.0; a }",
        "does not depend on `b` | use `b` in the formula, or remove it",
    );
    told(
        "nothing_required",
        "req Low \"L\" { attr a = 1.0 [W]; require a <= 2.0 [W] }",
        "req Low \"L\" { attr a = 1.0 [W] }",
        "P::Low: it has values, but no `require`",
    );
    told(
        "never_used",
        "req Low \"L\" { attr a = 1.0 [W]; attr b = a * 2.0 [W]; require b <= 2.0 [W] }",
        "req Low \"L\" { attr a = 1.0 [W]; attr b = 2.0 [W]; require a <= 2.0 [W] }",
        "no `require` uses `b`",
    );
    told(
        "no_initial",
        "state Mode { initial Off; mode Off }",
        "state Mode { mode Off }",
        "P::Mode: `Mode` does not say in which mode it starts | add `initial Off`",
    );
    told(
        "not_exhibited",
        "state Mode on Unit { initial Off; mode Off } part Unit { exhibit Mode }",
        "state Mode on Unit { initial Off; mode Off } part Unit {}",
        "add `exhibit Mode` to `part Unit`",
    );
}

#[test]
fn two_ports_that_fit_are_connected() {
    told(
        "not_connected",
        "part Unit { part p : Pump; part t : Tank; connect p.outlet -> t.inlet via Hose }",
        "part Unit { part p : Pump; part t : Tank }",
        "P::Unit: `p.outlet` and `t.inlet` fit each other, but nothing connects them \
         | add `connect p.outlet -> t.inlet via Hose`",
    );
    // The one that gives comes first, wherever it is declared.
    told(
        "not_connected",
        "part Unit { part p : Pump; part q : Pump }",
        "part Unit { part t : Tank; part p : Pump }",
        "add `connect p.outlet -> t.inlet via Hose`",
    );
    // Connected from further out, and a port that is for what is outside.
    let outside = "part Unit { part p : Pump } part Yard { part u : Unit; part t : Tank; \
                   connect u.p.outlet -> t.inlet via Hose }";
    assert!(found(&with_pump(outside), "not_connected").is_empty());
    let inside =
        "part Unit { part p : Pump; part t : Tank } part Yard { part u : Unit; part far : Tank; \
                  connect u.p.outlet -> far.inlet via Hose }";
    assert!(found(&with_pump(inside), "not_connected").is_empty());
    // One line is missing here, not two.
    let pumps = "part Unit { part p : Pump; part q : Pump; part t : Tank }";
    assert_eq!(found(&with_pump(pumps), "not_connected").len(), 1);
    // The interface for other ports is not the one to add.
    told(
        "not_connected",
        "",
        "port Duct { out water : Water } interface Air { end a : Duct; end b : ~Duct } \
         part Unit { part p : Pump; part t : Tank }",
        "add `connect p.outlet -> t.inlet via Hose`",
    );
    // Two of the same kind fit if the port has no direction.
    let rails = |word: &str, more: &str| {
        let src = format!(
            "{word} port Rail {{ out water : Water }} part A {{ port r : Rail }}
             part Two {{ part a : A; part b : A {more} }}"
        );
        found(&with_pump(&src), "not_connected").len()
    };
    assert_eq!(rails("", ""), 0);
    assert_eq!(rails("symmetric", ""), 1);
    assert_eq!(rails("symmetric", "connect a.r -> b.r"), 0);
}

/// `not a > b` is `(not a) > b`.
#[test]
fn not_needs_brackets() {
    let src = |condition: &str| {
        format!(
            "pkg P {{ req R \"R-1\" {{ attr t = 0.0 [kg]; attr on : Boolean = true; require {condition} }}
             part A {{ attr m = 1.0 [kg]; satisfy R id: \"R-1\" (bind t = m) }} }}"
        )
    };
    for right in [
        "not (t > 3.0)",
        "not on and t < 3.0",
        "not not (t > 3.0)",
        "not (on or t > 3.0)",
    ] {
        let report = MicroSession::new().apply_patch(&src(right), false);
        assert!(report.ok, "{right}: {:#?}", report.diagnostics);
    }
    for wrong in ["not t > 3.0", "not (t) > 3.0", "on and not t > 3.0"] {
        let report = MicroSession::new().apply_patch(&src(wrong), false);
        let found = &report.diagnostics[0];
        assert_eq!(found.code, "not_a_condition", "{wrong}: {found:#?}");
        assert!(found.fix.contains("not (t > 3.0)"), "{found:#?}");
    }
}

/// The problem of each finding of the quick check in an attribute of a part, and how to repair it.
fn in_value(attr: &str) -> Vec<String> {
    let text = format!(
        "pkg P {{ enum Mode {{ Off, On, Standby }}\npart A {{ attr isOn : Boolean = true; attr m = 1.0 [kg]\nattr {attr}\n}} }}"
    );
    let report = sysml_micro::MicroSession::new().apply_patch(&text, false);
    let errors = report.diagnostics.iter().filter(|d| d.line == Some(3));
    let errors = errors.filter(|d| format!("{:?}", d.severity) == "Error");
    errors
        .map(|d| format!("{} -> {}", d.problem, d.fix))
        .collect()
}

#[test]
fn a_value_that_is_no_number_is_read_too() {
    for good in [
        "x : Boolean = isOn",
        "x : Boolean = not isOn and m > 2.0 [kg]",
        "x : Boolean = (m > 2000.0 [g]) or m < 0.5 [kg]",
        "x : Boolean = TBD(\"open\")",
        "x : Boolean",
        "x : String = \"a b\"",
        "x : Mode = Mode::Off",
        "x = true [1]",
        "x : Mode = P::Mode::Off",
    ] {
        assert_eq!(in_value(good), Vec::<String>::new(), "{good}");
    }
    for (bad, said) in [
        ("x : Boolean = isOm", "unknown field `isOm`"),
        ("x : Boolean = m", "`m` is a value, not true or false"),
        ("x : Boolean = m > 2.0 [W]", "mismatch"),
        ("x : Boolean = m > 2.0 [W] and isOn", "mismatch"),
        ("x : Mode = Mode::On [kg]", "`Mode::On` is no number"),
        ("x = true [kg]", "`true` is no number"),
        ("x : Boolean = true 5", "`true 5` cannot be read"),
        ("x : String = nobody", "unknown field `nobody`"),
        ("x : String = \"a\" \"b\"", "cannot be read"),
        ("x : Mode = Off", "did you mean `Mode::Off`?"),
        ("x : Mode = Mode::Of", "did you mean `Mode::Off`?"),
        ("x : Mode = Mode::Standbi", "did you mean `Mode::Standby`?"),
        ("x : Mode = Mode::Broken", "declare the attribute"),
    ] {
        let found = in_value(bad);
        assert!(
            found.len() == 1 && found[0].contains(said),
            "{bad}: {found:#?}"
        );
    }
    let empty = sysml_micro::MicroSession::new()
        .apply_patch("pkg P { part A { attr x : Boolean = } }", false);
    assert!(empty.diagnostics[0]
        .problem
        .contains("write `true`, `false`, or a comparison"));
}

#[test]
fn a_value_that_goes_on_after_its_unit_needs_brackets() {
    for value in [
        "1.0 [W] + 2.0 [W] [W]",
        "1.0 [W] < 2.0 [W] [W]",
        "if true then 1.0 [W] else 2.0 [W] [W]",
    ] {
        let found = in_value(&format!("x = {value}"));
        assert_eq!(found.len(), 1, "{value}");
        let wanted = "write `attr x = (1.0 [kg] + 2.0 [kg]) [kg]`";
        assert!(found[0].contains(wanted), "{value}: {found:?}");
    }
    for good in [
        "(1.0 [kg] + 2.0 [kg]) [kg]",
        "(if isOn then 1.0 [kg] else m) [kg]",
        "1.0 [kg]; attr y = 2.0 [kg]",
        "1.0 [W] < 2.0 [W]",
        "if isOn then false else m > 2.0 [kg]",
    ] {
        assert_eq!(
            in_value(&format!("x = {good}")),
            Vec::<String>::new(),
            "{good}"
        );
    }
}

/// Each word that can stand before a definition, before each kind of definition: it is in the
/// SysML, or it is refused where it stands.
#[test]
fn a_word_before_a_definition_has_an_effect_or_is_refused() {
    const KINDS: [&str; 29] = [
        "pkg X {}",
        "import Types",
        "port X {}",
        "item X {}",
        "interface X { end a : Pipe; end b : ~Pipe }",
        "variation X : Motor { Motor }",
        "part X {}",
        "module X {}",
        "core X {}",
        "feature X {}",
        "product X(core: Base, features: []) {}",
        "enum X { A }",
        "attrdef X {}",
        "connection X { end a : Motor }",
        "flowdef X {}",
        "usage part x : Motor",
        "verify X on Motor { verifies Weak }",
        "analysis X on Motor { assert 1.0 < 2.0 }",
        "viewdef X {}",
        "view x : Plan",
        "metadata X {}",
        "req X {}",
        "concern X {}",
        "calc x(a: 1) -> 1 { a }",
        "action X(m: &mut Motor) { step go }",
        "state X on Motor { initial A mode A }",
        "alloc Motor -> Pump",
        "logic_fact x \"on(lamp)\"",
        "set Motor.power = 6.0 [W]",
    ];
    let model = |line: &str| {
        let text = with_pump(&format!(
            "viewdef Plan {{}} core Base {{}} pkg Types {{}}\n{line}"
        ));
        let mut session = MicroSession::new();
        let found = session.apply_patch(&text, false).diagnostics;
        let errors = found.into_iter().filter(|d| d.severity == Severity::Error);
        (session.emit_sysml(), errors.collect::<Vec<_>>())
    };
    let mut accepted = Vec::new();
    for kind in KINDS {
        let (plain, errors) = model(kind);
        assert!(errors.is_empty(), "{kind}: {errors:#?}");
        for word in ["library", "abstract", "symmetric", "individual", "usage"] {
            let line = format!("{word} {kind}");
            let (sysml, errors) = model(&line);
            let name = kind.split_whitespace().next().unwrap();
            if let [error] = &errors[..] {
                let problem = &error.problem;
                let expected = format!("`{word}` has no effect before `{name}`: it can stand");
                let is_told = problem.contains(&expected)
                    || word == "usage" && problem.contains("expected `part` after `usage`")
                    // `usage part x` needs a type.
                    || line == "usage part X {}" && problem.contains("expected `:`");
                assert!(is_told, "{line}: {error:#?}");
                continue;
            }
            assert!(errors.is_empty(), "{line}: {errors:#?}");
            accepted.push(format!("{word} {name}"));
            // A port that is the same from both sides has no word for it in SysML.
            assert!(plain != sysml || word == "symmetric", "{line} is lost");
        }
    }
    let expected =
        "library pkg, abstract port, symmetric port, abstract item, abstract interface, \
                    abstract part, individual part, abstract module, abstract core, \
                    abstract feature, abstract product, abstract attrdef, abstract connection, \
                    abstract flowdef, abstract viewdef, abstract metadata";
    assert_eq!(accepted.join(", "), expected);
}

#[test]
fn a_word_before_a_definition_stands_once_and_in_any_order() {
    let problem = |line: &str| {
        let report = check(&format!("pkg P {{\n{line}\n}}"));
        let found = report.diagnostics.into_iter().next();
        found.map(|d| (d.line, d.problem))
    };
    assert_eq!(problem("individual abstract part X {}"), None);
    assert_eq!(problem("symmetric abstract port X {}"), None);
    let twice = problem("abstract\nabstract part X {}").unwrap();
    assert_eq!(twice.0, Some(3), "{twice:?}");
    assert!(
        twice.1.contains("`abstract` stands here twice"),
        "{twice:?}"
    );
    let second = problem("abstract\nindividual port X {}").unwrap();
    assert_eq!(second.0, Some(3), "{second:?}");
    let patch = check("library in pkg P {}").diagnostics;
    assert!(patch[0].problem.contains("write `library upsert pkg Name"));
}

#[test]
fn a_verification_is_checked_as_a_requirement_is() {
    told(
        "unknown_name",
        "verify Try on Motor { verifies Weak }",
        "verify Try on Motor { verifies Weaks }",
        "P::Try: it verifies `Weaks`, but no `req` has that name | did you mean `Weak`?",
    );
    told(
        "mixed_units_constraint",
        "verify Try on Motor { verifies Weak; pass if power <= 5.0 [W] }",
        "verify Try on Motor { verifies Weak; pass if power <= 5.0 [kg] }",
        "P::Try: ",
    );
}

/// `when` after a transition that waits for a time, and not for an event.
#[test]
fn a_condition_without_an_event_knows_the_units_of_the_part() {
    for path in ["target.power", "subject.power", "power"] {
        let state = |unit: &str| {
            format!(
                "part Lamp {{ attr power = 1.0 [W] exhibit Life }}
                 state Life on Lamp {{ initial Cold mode Cold mode Warm
                 after 1.0 [s] from Cold -> Warm when {path} > 2.0 [{unit}]
                 after 1.0 [s] from Warm -> Cold }}"
            )
        };
        told("mixed_units_guard", &state("W"), &state("kg"), "P::Life: ");
    }
}

#[test]
fn a_package_ends_where_it_does() {
    for end in ["}", "/// A note at the end.\n}", "// One more.\n}"] {
        let report = check(&format!("pkg P {{ part A {{}} {end}"));
        assert!(report.ok, "{end}: {:#?}", report.diagnostics);
    }
    for open in ["pkg P { part A {}", "pkg P {", "pkg P { /// A note."] {
        let found = check(open).diagnostics;
        assert!(
            found[0].problem.contains("expected `}`"),
            "{open}: {found:#?}"
        );
    }
}

#[test]
fn every_kind_of_definition_has_the_types_of_the_first() {
    let kinds = [
        ("item", ""),
        ("port", ""),
        ("attrdef", ""),
        ("interface", ""),
        ("connection", ""),
        ("flowdef", ""),
        ("req", " \"NAME\" on Motor"),
    ];
    for (kind, of) in kinds {
        let said = |name: &str, base: &str, value: &str| {
            format!("{kind} {name}{of} {base} {{ attr mode {value} }}").replace("NAME", name)
        };
        let satisfied = match kind {
            "req" => "satisfy First id: \"First\" satisfy Second id: \"Second\"",
            _ => "",
        };
        let src = format!(
            "pkg P {{ enum Mode {{ Off, On }} part Motor {{ {satisfied} }}
             pkg Inner {{ {} {} }} }}",
            said("First", "", ": Mode = Mode::Off"),
            said("Second", ":> First", "= Mode::On").replace("attr mode", "attr :>> mode"),
        );
        let mut session = MicroSession::new();
        let report = session.apply_patch(&src, true);
        assert!(report.ok, "{kind}: {:#?}", report.diagnostics);
        let text = session.emit_sysml();
        assert!(
            text.contains("attribute : Mode :>> mode default Mode::On;"),
            "{kind}: {text}"
        );
    }
}

#[test]
fn what_is_open_in_a_state_machine_is_kept() {
    let src = "pkg P { part Lamp { exhibit Life }
               state Life on Lamp @tbd(\"the night mode is open\") { initial Off mode Off } }";
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    assert!(session.emit_sysml().contains("the night mode is open"));
}

#[test]
fn a_comparison_says_itself_that_it_is_true_or_false() {
    for (value, words) in [
        (
            "1.0 [W] and true",
            "`1.0 [W] and true` is a value, not true or false",
        ),
        (
            "1.0 [W] && true",
            "`1.0 [W] && true` is a value, not true or false",
        ),
        (
            "if isOn then true else 2.0",
            "in one `if`, `true` is true or false and `2.0` is a value",
        ),
        ("m > 2.0 [W]", "dimension mismatch in `>`"),
        (
            "(m > 2.0 [kg]) [kg]",
            "is no number, but it has the unit `[kg]`",
        ),
    ] {
        let found = in_value(&format!("x = {value}"));
        assert_eq!(found.len(), 1, "{value}: {found:?}");
        assert!(found[0].contains(words), "{value}: {found:?}");
    }
}

/// What redefines a mode, a text, or what is true or false need not say its type again.
#[test]
fn a_redefined_attribute_has_the_type_of_the_first() {
    let base = "pkg P { enum Mode { Off, On }
         part Lamp { attr mode : Mode = Mode::Off attr label : String = \"a\" attr count : Integer = 1 [1]
                     attr lit : Boolean = true attr hot : Boolean = false attr mass = 1.0 [kg] }
         part Named :> Lamp {} part Big :> Named {";
    for (value, sysml) in [
        (
            "attr :>> mode = Mode::On",
            "attribute : Mode :>> mode default Mode::On;",
        ),
        (
            "attr :>> mode = TBD(\"which one\")",
            "attribute : Mode :>> mode {",
        ),
        (
            "attr :>> label = \"b\"",
            "attribute : String :>> label default \"b\";",
        ),
        (
            "attr :>> lit = hot",
            "attribute : Boolean :>> lit default hot;",
        ),
        (
            "attr :>> lit = not hot",
            "attribute : Boolean :>> lit default not hot;",
        ),
        (
            "attr :>> lit = mass > 2.0 [kg]",
            "attribute : Boolean :>> lit default mass > 2.0 [kg];",
        ),
        (
            "attr :>> lit = if hot then false else true",
            "attribute : Boolean :>> lit default if hot ? false else true;",
        ),
        (
            "attr heavy = mass > 2.0 [kg] and not hot",
            "attribute heavy : Boolean default mass > 2.0 [kg] and not hot;",
        ),
        (
            "attr other = \"b\"",
            "attribute other : String default \"b\";",
        ),
        (
            "attr :>> count = 2.5 [1]",
            "attribute : Real :>> count default 2.5;",
        ),
        (
            "attr :>> mass = (if hot then 2.0 [kg] else 3.0 [kg]) [kg]",
            "attribute : Real :>> mass default (if hot ? 2.0 [kg] else 3.0 [kg]) [kg];",
        ),
    ] {
        let mut session = MicroSession::new();
        let report = session.apply_patch(&format!("{base} {value} }} }}"), true);
        assert!(report.ok, "{value}: {:#?}", report.diagnostics);
        let text = session.emit_sysml();
        assert!(text.contains(sysml), "{value}: {text}");
    }
    let report = check(&format!("{base} attr :>> mass = TBD(\"why\") }} }}"));
    assert_eq!(report.diagnostics[0].code, "missing_unit", "{report:#?}");
}

/// What is true or false is no number: nothing computes with it or compares it with one.
#[test]
fn nothing_computes_with_true_or_false() {
    let with = |value: &str| {
        format!(
            "pkg P {{ enum Mode {{ Off, On }} part A {{ part b : B; attr isHot : Boolean = true;
               attr isOn = true; attr mode : Mode = Mode::On; attr m = 2.0 [kg]; attr n = 3.0 [1]; attr x = {value} }}
             part B {{ attr isOpen : Boolean = false }} }}"
        )
    };
    let code = "truth_as_number";
    for (wrong, named) in [
        ("isHot + 1.0", "isHot"),
        ("1.0 - isHot", "isHot"),
        ("m * isOn", "isOn"),
        ("n / (n > 2.0)", "n > 2.0"),
        ("true + 1.0", "true"),
        ("b.isOpen * 2.0", "b.isOpen"),
        ("-isHot", "isHot"),
        ("abs(isHot)", "isHot"),
        ("max(n, isHot)", "isHot"),
        ("isHot == 1.0", "isHot"),
        ("n != isHot", "isHot"),
        ("isHot == Mode::On", "isHot"),
        ("isHot < isOn", "isHot"),
        ("if isOn then isHot else 2.0", "isHot"),
        ("(if isOn then 2.0 [kg] else isHot) + m", "isHot"),
        ("m + ((isHot) [kg] + m)", "isHot"),
    ] {
        let all = found(&with(wrong), code);
        assert!(!all.is_empty(), "{wrong} is not refused");
        assert!(
            all[0]
                .problem
                .contains(&format!("`{named}` is true or false")),
            "{:#?}",
            all[0]
        );
    }
    for right in [
        "(if isHot then 1.0 else 0.0) + n",
        "isHot and n > 2.0",
        "isHot == isOn",
        "isHot != (n > 2.0)",
        "isHot == true",
        "if isOn then isHot else b.isOpen",
        "mode == Mode::On",
        "not isHot",
        "if isOn then m else 2.0 * m",
    ] {
        let report = check(&with(right));
        assert!(report.ok, "{right}: {:#?}", report.diagnostics);
    }
    // A name that is nowhere is told once.
    assert_eq!(found(&with("isHot == nowhere"), code).len(), 0);
}

/// What stands after `if` is true or false, wherever the `if` is.
#[test]
fn an_if_asks_something() {
    let with = |value: &str| {
        format!(
            "pkg P {{ calc half(x: W) -> W {{ x / 2.0 }}
             part A {{ part b : B; attr isHot : Boolean = true; attr isOn = true; attr m = 2.0 [kg];
               attr w = 1.0 [W]; attr n = 3.0 [1]; attr x = {value} }}
             part B {{ attr isOpen : Boolean = false; attr n = 1.0 [1] }} }}"
        )
    };
    for (wrong, named) in [
        ("if 2.0 then 1.0 else 3.0", "2.0"),
        ("if m then 1.0 else 3.0", "m"),
        ("if b.n then 1.0 else 3.0", "b.n"),
        ("if n + 1.0 then 1.0 else 3.0", "n + 1.0"),
        ("if half(w) then 1.0 else 3.0", "half(w)"),
        (
            "1.0 + (if isHot then (if n then 1.0 else 2.0) else 3.0)",
            "n",
        ),
        (
            "if (if isHot then n else 2.0) then 1.0 else 3.0",
            "if isHot then n else 2.0",
        ),
    ] {
        let all = found(&with(wrong), "not_a_condition");
        assert_eq!(all.len(), 1, "{wrong}: {all:#?}");
        let problem = &all[0].problem;
        let said = format!("`{named}` after `if` is a value, not true or false");
        assert!(problem.starts_with(&said), "{wrong}: {problem}");
    }
    for right in [
        "if isHot then 1.0 else 3.0",
        "if isOn and n > 2.0 then 1.0 else 3.0",
        "if b.isOpen then 1.0 else 3.0",
        "if not isHot then 1.0 else 3.0",
        "if true then 1.0 else 3.0",
        "if (if isHot then isOn else n > 1.0) then 1.0 else 3.0",
    ] {
        let report = check(&with(right));
        assert!(report.ok, "{right}: {:#?}", report.diagnostics);
    }
    // A name that is nowhere is told, and nothing else.
    let text = with("if nowhere then 1.0 else 3.0");
    assert_eq!(found(&text, "not_a_condition").len(), 0);
    assert!(!check(&text).ok);
}
