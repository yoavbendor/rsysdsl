//! Each kind of formula in each place, with the SysML and the Rust that it becomes, or why it is refused.

use super::*;

const NAMES: &[(&str, &str)] = &[
    ("mass", "mass"),
    ("max_mass", "maxMass"),
    ("rotor", "rotor"),
];

/// The SysML and the Rust, or the message.
fn translated(expr: &str, place: &str) -> (String, String) {
    let names = NAMES.iter().map(|(a, b)| (a.to_string(), b.to_string()));
    let names: BTreeMap<_, _> = names.collect();
    let ctx = match place {
        "requirement" => ExprContext::Requirement { fields: &names },
        "guard" => ExprContext::TransitionGuard { has_subject: false },
        "guard of a part" => ExprContext::TransitionGuard { has_subject: true },
        "calc" => ExprContext::Calc { bindings: &names },
        "action" => ExprContext::Action { bindings: &names },
        other => panic!("{other}"),
    };
    let expr: Expr = syn::parse_str(expr).unwrap();
    match transpile_expr(&expr, &ctx) {
        Ok(done) => (done.sysml, done.rust.to_string()),
        Err(e) => (format!("error: {e}"), String::new()),
    }
}

/// Place, formula, SysML (the name of a calc or a value of another package is looked up later), and Rust with `N(x)` for the number in `x`.
const FORMULAS: &[(&str, &str, &str, &str)] = &[
    (
        "requirement",
        "mass <= max_mass",
        "mass <= maxMass",
        "(N(self.mass) <= N(self.max_mass))",
    ),
    (
        "requirement",
        "self.max_mass > 2",
        "maxMass > 2",
        "(N(self.max_mass) > N(2f64))",
    ),
    (
        "requirement",
        "mass == 2.5",
        "mass == 2.5",
        "((self.mass) == (2.5))",
    ),
    (
        "requirement",
        "mass != 2.5",
        "mass != 2.5",
        "((self.mass) != (2.5))",
    ),
    (
        "requirement",
        "mass == true",
        "mass == true",
        "((self.mass) == (true))",
    ),
    (
        "requirement",
        r#"mass == "a\"\\b""#,
        r#"mass == "a\"\\b""#,
        r#"((self.mass) == ("a\"\\b"))"#,
    ),
    (
        "requirement",
        "!(mass > 1.0)",
        "not (mass > 1.0)",
        "!(((N(self.mass) > N(1.0))))",
    ),
    (
        "requirement",
        "-mass < 1.0",
        "-mass < 1.0",
        "(N(-(N(self.mass))) < N(1.0))",
    ),
    (
        "guard",
        "event.oil_level < 3.0",
        "payload.oilLevel < 3.0",
        "(N(__sysml_event.oil_level) < N(3.0))",
    ),
    (
        "guard",
        "event.a.b_c",
        "payload.a.bC",
        "__sysml_event.a.b_c",
    ),
    (
        "guard of a part",
        "subject.r#in",
        "target.'in'",
        "__sysml_subject.r#in",
    ),
    (
        "calc",
        "mass + max_mass * 2",
        "mass + maxMass * 2",
        "(mass + (max_mass * 2))",
    ),
    (
        "calc",
        "mass - 1.0 / rotor",
        "mass - 1.0 / rotor",
        "(mass - (1.0 / rotor))",
    ),
    (
        "calc",
        "mass >= 1.0 && mass < 2.0 || rotor.is_on",
        "mass >= 1.0 and mass < 2.0 or rotor.isOn",
        "(((((mass >= 1.0)) && ((mass < 2.0)))) || (rotor.is_on))",
    ),
    ("calc", "-(-mass)", "-(-mass)", "-((-(mass)))"),
    ("calc", "--mass", "-(-mass)", "-(-(mass))"),
    ("calc", "(mass as f64)", "mass", "(mass as f64)"),
    ("calc", "(1 as f64)", "(1)", "(1 as f64)"),
    (
        "calc",
        "(rotor.speed as f64)",
        "rotor.speed",
        "(rotor.speed as f64)",
    ),
    (
        "calc",
        "((mass + 1.0) as f64)",
        "(mass + 1.0)",
        "((mass + 1.0) as f64)",
    ),
    (
        "calc",
        "if mass > 1.0 { mass } else { 1.0 } + 2.0",
        "(if mass > 1.0 ? mass else 1.0) + 2.0",
        "(if (mass > 1.0) { mass } else { 1.0 } + 2.0)",
    ),
    (
        "calc",
        "if mass > 1.0 { 1 } else if mass > 0.5 { 2 } else { 3 }",
        "if mass > 1.0 ? 1 else if mass > 0.5 ? 2 else 3",
        "if (mass > 1.0) { 1 } else { if (mass > 0.5) { 2 } else { 3 } }",
    ),
    (
        "calc",
        "mass.min(max_mass)",
        "RealFunctions::min(mass, maxMass)",
        "mass.min(max_mass)",
    ),
    (
        "calc",
        "(mass - 1.0).abs()",
        "RealFunctions::abs(mass - 1.0)",
        "(mass - 1.0).abs()",
    ),
    ("calc", "rotor.value()", "rotor", "rotor.value()"),
    (
        "guard of a part",
        "(event.a - 1.0).abs() > subject.b.min(event.a)",
        "RealFunctions::abs(payload.a - 1.0) > RealFunctions::min(target.b, payload.a)",
        "(N(N((N(__sysml_event.a) - N(1.0))).abs()) > N(N(__sysml_subject.b).min(N(__sysml_event.a))))",
    ),
    (
        "guard of a part",
        "event.a.value() < 1.0",
        "payload.a < 1.0",
        "(N(__sysml_event.a.value()) < N(1.0))",
    ),
    (
        "calc",
        "(mass - rotor).value() * 2.0",
        "(mass - rotor) * 2.0",
        "((mass - rotor).value() * 2.0)",
    ),
    (
        "calc",
        "lib::warm_up(mass, 1.0)",
        "\u{1}=lib :: __sysml_calc_marker_warm_up\u{1}(mass, 1.0)",
        "lib::warm_up(mass, 1.0)",
    ),
    (
        "calc",
        r#"Quantity::new(mass, "m/s^2")"#,
        "mass [m/s^2]",
        r#"Quantity::new(mass, "m/s^2")"#,
    ),
    (
        "calc",
        r#"Quantity::new(-mass, "W/°C")"#,
        "(-mass) [W/'°C']",
        r#"Quantity::new(-(mass), "W/°C")"#,
    ),
    (
        "calc",
        r#"Quantity::new(1.0, "1/(kg*K)")"#,
        "1.0 [1/(kg*K)]",
        r#"Quantity::new(1.0, "1/(kg*K)")"#,
    ),
    (
        "action",
        "Mode::Boost",
        "\u{1}Mode :: Boost\u{1}",
        "Mode::Boost",
    ),
    ("action", "&mut mass", "mass", "&mut mass"),
    ("action", "*mass", "mass", "*mass"),
];

#[test]
fn a_formula_means_the_same_in_sysml_and_rust() {
    let mut wrong = Vec::new();
    for (place, expr, sysml, rust) in FORMULAS {
        let rust = rust.replace("N(", "::sysml_dsl::core_contracts::ToScalar::to_scalar(");
        let rust: TokenStream = rust.parse().unwrap();
        let found = translated(expr, place);
        if found != (sysml.to_string(), rust.to_string()) {
            wrong.push(format!(
                "{place}: {expr}\n  {}\n  {}\n  {rust}",
                found.0, found.1
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Place, formula, and words of the message.
const REFUSED: &[(&str, &str, &str)] = &[
    (
        "requirement",
        "speed",
        "unknown requirement attribute `speed`",
    ),
    (
        "requirement",
        "self.speed",
        "unknown requirement field `self.speed`",
    ),
    (
        "requirement",
        "other.mass",
        "as `<field>` or `self.<field>`",
    ),
    (
        "requirement",
        "Mode::Boost",
        "qualified paths are not allowed",
    ),
    ("requirement", "&mass", "untranspilable"),
    ("requirement", "*mass", "only `!` and unary `-`"),
    ("requirement", "mass as f64", "untranspilable"),
    ("requirement", "mass.abs()", "untranspilable"),
    ("requirement", "weigh(mass)", "function calls are forbidden"),
    ("requirement", "mass % 2.0", "unsupported binary operator"),
    ("requirement", "'c'", "unsupported literal"),
    ("requirement", "self.0", "tuple index"),
    ("requirement", "(mass).a", "unsupported receiver"),
    ("requirement", "if mass > 1.0 { mass }", "require an `else`"),
    (
        "requirement",
        "if mass > 1.0 { mass; } else { mass }",
        "without semicolon",
    ),
    (
        "requirement",
        "if mass > 1.0 { } else { mass }",
        "a single result expression",
    ),
    ("guard", "event", "use `event.<field>` to access"),
    (
        "guard",
        "subject",
        "`subject` is not allowed in #[sysml::transition] guard; use `event.<field>`",
    ),
    (
        "guard of a part",
        "subject",
        "use `subject.<field>` to access",
    ),
    (
        "guard of a part",
        "mass",
        "use `event.<field>` or `subject.<field>`",
    ),
    (
        "guard",
        "subject.mass",
        "requires `#[sysml::state(subject = PartType)]`",
    ),
    (
        "guard",
        "other.mass",
        "guard root must be `event` (found `other`)",
    ),
    (
        "guard of a part",
        "other.mass",
        "guard root must be `event` or `subject` (found `other`)",
    ),
    (
        "guard of a part",
        "event.a.sin()",
        "no function for this method",
    ),
    ("calc", "speed", "unknown variable `speed` in a"),
    ("calc", "speed.a", "unknown variable `speed` in #"),
    ("calc", "Mode::Boost", "qualified paths are not allowed"),
    ("calc", "&mass", "untranspilable"),
    ("calc", "*mass", "only `!` and unary `-`"),
    ("calc", "mass.sin()", "no function for this method"),
    ("calc", "mass.min()", "no function for this method"),
    ("calc", "(mass)(1.0)", "only direct calls"),
    ("calc", "Quantity::new(mass, unit)", "write the unit out"),
    ("calc", r#"Quantity::new(mass, "blah")"#, "blah"),
    ("calc", "a::b.c", "expected simple identifier"),
];

#[test]
fn a_formula_without_a_meaning_is_refused() {
    for (place, expr, words) in REFUSED {
        let (message, _) = translated(expr, place);
        let is_refused = message.starts_with("error: ") && message.contains(words);
        assert!(is_refused, "{place}: {expr}: {message}");
    }
}

#[test]
fn a_called_calc_has_to_be_one() {
    let names = BTreeMap::new();
    let expr: Expr = syn::parse_str("lib::warm_up(cool(1.0), 2.0)").unwrap();
    let done = transpile_expr(&expr, &ExprContext::Calc { bindings: &names }).unwrap();
    let markers = done.calc_callees.iter().map(calc_marker_path);
    let markers: Vec<_> = markers
        .map(|p| quote!(#p).to_string().replace(' ', ""))
        .collect();
    let expected = [
        "__sysml_calc_marker_cool",
        "lib::__sysml_calc_marker_warm_up",
    ];
    assert_eq!(markers, expected);
}

/// `one_unit` marks a value of another unit with how to convert it. SysML does not see the mark.
#[test]
fn values_in_two_units_are_compared_in_one() {
    let of = |op: &str| translated(&format!("mass {op} __sysml_in_unit(rotor, HOW)"), "calc");
    let (is, is_not) = (of("=="), of("!="));
    assert_eq!(
        (is.0.as_str(), is_not.0.as_str()),
        ("mass == rotor", "mass != rotor")
    );
    assert!(
        is.1.starts_with('{') && is.1.contains("= HOW ;"),
        "{}",
        is.1
    );
    assert_eq!(is_not.1, format!("(! {})", is.1));
    let sum = of("+").1;
    assert!(
        sum.starts_with("(mass + {") && sum.contains("of (rotor"),
        "{sum}"
    );
}
