//! A formula as text for a message: with the numbers as they were written.

use sysml_ir::expr::{BinOp, Expr};

pub(crate) fn text_of(expr: &Expr) -> String {
    text(expr, 0)
}

/// `expr` inside an operator that binds as strongly as `outer`.
fn text(expr: &Expr, outer: u8) -> String {
    let inside = |e| text(e, 0);
    let (own, out) = match expr {
        Expr::Num { text, .. } => (9, text.clone()),
        Expr::Bool(b) => (9, b.to_string()),
        Expr::Str(s) => (9, format!("\"{s}\"")),
        Expr::Ref(path) => (9, path.join(".")),
        Expr::WithUnit(e, unit) => (8, format!("{} [{unit}]", text(e, 9))),
        Expr::Neg(e) => (7, format!("-{}", text(e, 7))),
        // `not a < b` is `(not a) < b`.
        Expr::Not(e) => (7, format!("not {}", text(e, 7))),
        Expr::Bin(op, l, r) => {
            let own = strength(*op);
            let (l, r) = (text(l, own), text(r, own + 1));
            (own, format!("{l} {} {r}", op.symbol()))
        }
        Expr::If(c, t, e) => {
            let (c, t, e) = (inside(c), inside(t), inside(e));
            (0, format!("if {c} then {t} else {e}"))
        }
        Expr::Call(name, args) => {
            let args: Vec<_> = args.iter().map(inside).collect();
            (9, format!("{name}({})", args.join(", ")))
        }
        other => (9, sysml_ir::expr::render(other)),
    };
    match own < outer {
        true => format!("({out})"),
        false => out,
    }
}

fn strength(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::Mul | BinOp::Div => 6,
        BinOp::Add | BinOp::Sub => 5,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formula_is_written_as_it_was_read() {
        for text in [
            "a or b and c",
            "(a or b) and c",
            "a - (b - c) * d",
            "(a + b) * c / d",
            "a + b <= c",
            "(a or b) == c",
            "-(a + b) + 2.0 [kg]",
            "not (a and b)",
            "(a and b) == c",
            "a == b and c",
            "a <= b + c",
            "a == b + c and d",
        ] {
            assert_eq!(text_of(&sysml_ir::expr::parse_expr(text).unwrap()), text);
        }
    }
}
