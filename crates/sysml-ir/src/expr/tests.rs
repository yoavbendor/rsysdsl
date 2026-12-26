use super::*;

/// A formula, and how it is understood: parentheses around each operation.
const FORMULAS: &[(&str, &str)] = &[
    ("1", "1"),
    ("1.50", "1.5"),
    ("2.", "2"),
    (".5", "0.5"),
    ("2e3+1", "(2000 + 1)"),
    ("2.5E-1", "0.25"),
    ("2e+2", "200"),
    ("1..n", "1..n"),
    ("a + 1..n * 2", "(a + 1)..(n * 2)"),
    ("a - b - c", "((a - b) - c)"),
    ("a + b * c / d", "(a + ((b * c) / d))"),
    ("-a * b", "(-a * b)"),
    ("-(a + b)", "-(a + b)"),
    ("--a", "--a"),
    ("+a", "a"),
    ("a - -b", "(a - -b)"),
    ("not a == b", "(not a == b)"),
    ("not (a == b)", "not (a == b)"),
    ("!a", "not a"),
    ("a < b", "(a < b)"),
    ("a <= b", "(a <= b)"),
    ("a > b", "(a > b)"),
    ("a >= b", "(a >= b)"),
    ("a != b", "(a != b)"),
    ("a<b == c>d != e", "(((a < b) == (c > d)) != e)"),
    ("a or b and c == d", "(a or (b and (c == d)))"),
    ("a and b or c and d or e", "(((a and b) or (c and d)) or e)"),
    ("a and b and c", "((a and b) and c)"),
    ("a || b && c", "(a or (b and c))"),
    ("a | b & c", "(a or (b and c))"),
    ("if a > 1 ? b else c + 1", "(if (a > 1) ? b else (c + 1))"),
    ("if a then b else c", "(if a ? b else c)"),
    (
        "if a ? if b ? c else d else e",
        "(if a ? (if b ? c else d) else e)",
    ),
    ("(if a ? b else c) + 1", "((if a ? b else c) + 1)"),
    ("true == false", "(true == false)"),
    (r#"a == "x + \"é\" ] y""#, r#"(a == "x + "é" ] y")"#),
    (r#""""#, r#""""#),
    ("a.b.c", "a.b.c"),
    ("P::Q::a.b", "P::Q::a.b"),
    ("'top speed' + 'LM-5'::x", "(top speed + LM-5::x)"),
    ("notes + iffy", "(notes + iffy)"),
    ("a +é", "(a + é)"),
    (
        "2e",
        "at byte 1: unexpected trailing input, found Name(\"e\")",
    ),
    ("größe_2 * 2", "(größe_2 * 2)"),
    ("5 [ m/s^2 ]", "5 [m/s^2]"),
    ("(a + b) [kg] * 2", "((a + b) [kg] * 2)"),
    ("F()", "F()"),
    ("P::F(a, 1 + 2)", "P::F(a, (1 + 2))"),
    ("new Beep()", "new Beep()"),
    (
        "new Beep(volume = 1, 'how long' = a.b)",
        "new Beep(volume = 1, how long = a.b)",
    ),
    ("\ta\n+\r\nb ", "(a + b)"),
];

#[test]
fn a_formula_is_understood_as_sysml_does() {
    let mut wrong = Vec::new();
    for (text, meaning) in FORMULAS {
        let found = parse_expr(text).map_or_else(|e| e.to_string(), |e| render(&e));
        if found != *meaning {
            wrong.push(format!("{text}\n  {found}\n  {meaning}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Text that is no formula, and the error.
const REFUSED: &[(&str, &str)] = &[
    (
        "",
        "at byte 0: expected an operand, found end of expression",
    ),
    (
        "a +",
        "at byte 3: expected an operand, found end of expression",
    ),
    (
        "a b",
        r#"at byte 2: unexpected trailing input, found Name("b")"#,
    ),
    (
        "a < b < c",
        r#"at byte 6: unexpected trailing input, found Sym("<")"#,
    ),
    (
        "1..2..3",
        r#"at byte 4: unexpected trailing input, found Sym("..")"#,
    ),
    ("(a", "at byte 2: expected `)`, found end of expression"),
    (
        "if a",
        "at byte 4: expected `?` or `then` after `if` condition, found end of expression",
    ),
    (
        "if a ? b",
        "at byte 8: expected `else`, found end of expression",
    ),
    ("F(a b)", r#"at byte 4: expected `,`, found Name("b")"#),
    (
        "a.1",
        r#"at byte 1: unexpected trailing input, found Num(0.1, ".1")"#,
    ),
    (
        "a.",
        "at byte 2: expected a name after `.`, found end of expression",
    ),
    (
        "new 1",
        r#"at byte 4: expected a name after `new`, found Num(1.0, "1")"#,
    ),
    (
        "new",
        "at byte 3: expected a name after `new`, found end of expression",
    ),
    ("new B", "at byte 5: expected `(`, found end of expression"),
    (
        "new B(1)",
        r#"at byte 6: expected a name before `=`, found Num(1.0, "1")"#,
    ),
    ("new B(a)", r#"at byte 7: expected `=`, found Sym(")")"#),
    ("2 'top", "at byte 2: unterminated quoted name"),
    ("P::'top", "at byte 0: unterminated quoted name"),
    (r#"2 "top"#, "at byte 2: unterminated string"),
    (r#"2 "top\""#, "at byte 2: unterminated string"),
    ("2 [kg", "at byte 2: unterminated unit `[...`"),
    ("a # b", "at byte 2: unexpected character `#`"),
    ("a + €", "at byte 4: unexpected character `€`"),
    ("a +€", "at byte 3: unexpected character `€`"),
    (
        "a.+",
        r#"at byte 2: expected a name after `.`, found Sym("+")"#,
    ),
    ("P::", "at byte 1: unexpected character `:`"),
];

#[test]
fn what_is_no_formula_is_refused() {
    let mut wrong = Vec::new();
    for (text, error) in REFUSED {
        let found = parse_expr(text).map_or_else(|e| e.to_string(), |e| render(&e));
        if found != *error {
            wrong.push(format!("{text}\n  {found}\n  {error}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
