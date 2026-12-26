//! Values with a unit: `2.5 [kg]`, `(a / b) [m/s]`.

use sysml_ir::names::{escape_qualified, escape_sysml_name, quoted_len};

/// `value [unit]`, or the value alone.
pub(crate) fn with_unit(value: &str, unit: &Option<String>) -> String {
    match unit {
        Some(unit) => format!("{} {}", unit_operand(value), format_unit(unit)),
        None => value.to_string(),
    }
}

/// The value in front of a `[unit]` suffix. The suffix binds tighter than any operator, so
/// `a / b [s]` reads as `a / (b [s])`: a compound expression is wrapped, `(a / b) [s]`.
/// A number or a single (dotted) name is written as is.
fn unit_operand(val: &str) -> std::borrow::Cow<'_, str> {
    let v = val.trim();
    let simple = v.parse::<f64>().is_ok()
        || v.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '\''))
        || is_one_group(v);
    if simple {
        std::borrow::Cow::Borrowed(val)
    } else {
        std::borrow::Cow::Owned(format!("({v})"))
    }
}

/// `(...)` whose opening parenthesis closes at the end (not `(a) + (b)`).
fn is_one_group(v: &str) -> bool {
    if !(v.starts_with('(') && v.ends_with(')')) {
        return false;
    }
    let mut depth = 0i32;
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 < v.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// Format a SysML v2 unit bracket expression, e.g. `kg` -> `[kg]`, `m/s` -> `[m/s]`,
/// `m^3/s` -> `[m^3/s]`, `J/(kg*K)` -> `[J/(kg*K)]`, `°C` -> `['°C']`, `W/°C` -> `[W/'°C']`.
///
/// Composite units are emitted as unquoted KerML operator expressions over the OMG `SI::*`
/// unit atoms (`*`, `/`, `^`, parentheses), so each atom resolves against the standard library;
/// only atoms that are not plain identifiers (e.g. `°C`, `Ω`) are quoted individually.
fn format_unit(unit: &str) -> String {
    let unit = unit.trim();
    let pieces = unit_pieces(unit);
    let is_known = || sysml_core::units::parse_unit(unit).is_some();
    // Also of units that the table does not have, such as `bit/s`; but `force (psi)` is one name.
    let is_formula = pieces.len() > 1 && (is_formula_of_names(&pieces) || is_known());
    let written: String = match is_formula {
        true => pieces.iter().map(|p| unit_piece(p)).collect(),
        false if unit.contains("::") => escape_qualified(unit),
        false => escape_sysml_name(unit),
    };
    format!("[{written}]")
}

const UNIT_SIGNS: [char; 5] = ['/', '*', '^', '(', ')'];

/// The names, numbers and signs of a unit; a quoted name can have signs in it.
fn unit_pieces(unit: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = unit;
    while !rest.is_empty() {
        let quoted = quoted_len(rest).unwrap_or(0);
        let len = match rest[quoted..].find(UNIT_SIGNS) {
            Some(0) if quoted == 0 => 1,
            Some(sign) => quoted + sign,
            None => rest.len(),
        };
        pieces.push(rest[..len].trim());
        rest = rest[len..].trim_start();
    }
    pieces
}

fn is_unit_number(piece: &str) -> bool {
    piece.chars().all(|c| c.is_ascii_digit() || c == '-')
}

fn is_formula_of_names(pieces: &[&str]) -> bool {
    let is_word = |p: &str| p.chars().all(|c| c.is_alphanumeric() || c == '_');
    let mut shape = String::new();
    for piece in pieces {
        shape += match *piece {
            "^" => "*",
            sign if sign.starts_with(UNIT_SIGNS) => sign,
            p if is_unit_number(p) || quoted_len(p) == Some(p.len()) || is_word(p) => "a",
            _ => return false,
        };
    }
    sysml_ir::expr::parse_expr(&shape).is_ok()
}

fn unit_piece(piece: &str) -> String {
    match piece.starts_with(UNIT_SIGNS) || is_unit_number(piece) {
        true => piece.to_string(),
        false => escape_sysml_name(piece),
    }
}

#[cfg(test)]
mod tests {
    use super::{format_unit, unit_operand};

    #[test]
    fn a_compound_value_is_in_parentheses() {
        for simple in [
            "2.5",
            "-1e-3",
            "a",
            "battery.energy_2",
            "P::'top'",
            "(a / b)",
            "((a) + (b))",
        ] {
            assert_eq!(unit_operand(simple), simple);
        }
        for compound in ["a / b", "(a) + (b)", "a * (b)", "(a) * b", "-a", "f(a)"] {
            assert_eq!(unit_operand(compound), format!("({compound})"));
        }
    }

    #[test]
    fn a_unit_is_a_name_or_a_formula_of_names() {
        // As it is written already.
        for unit in [
            "kg",
            "m/s",
            "1/h",
            "N*m",
            "m^3/s",
            "m/s^-2",
            "J/(kg*K)",
            "'km/h'",
            "bit/s",
            "bit/s^-2",
            "my_unit/(s*bit)",
            "Lib::tick",
            "Lib::'my tick'",
            "'my unit'/h",
            "h*'my unit'",
            "'a b'/'c/d'",
            "'x::y'",
            r"'it\'s'/h",
        ] {
            assert_eq!(format_unit(unit), format!("[{unit}]"));
        }
        for (unit, written) in [
            ("°C", "'°C'"),
            ("W/°C", "W/'°C'"),
            (" m / s ", "m/s"),
            ("bit / s", "bit/s"),
            ("Lib::my tick", "Lib::'my tick'"),
            // A name with such a sign in it is a name still.
            (
                "pound-force per square inch (psi)",
                "'pound-force per square inch (psi)'",
            ),
            ("pound-force/s", "'pound-force/s'"),
            ("two words/s", "'two words/s'"),
            ("tick/", "'tick/'"),
            ("/", "'/'"),
        ] {
            assert_eq!(format_unit(unit), format!("[{written}]"));
        }
    }
}
