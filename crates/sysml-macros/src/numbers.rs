//! Refuses what Rust does to numbers and SysML does not (see `sysml_core::numbers`).

use quote::quote_spanned;
use syn::spanned::Spanned;
use syn::visit_mut::{self, VisitMut};
use syn::{parse_quote_spanned, BinOp, Block, Expr};

/// The body, with checks around the operands of its divisions and casts. They cost nothing.
pub fn checked(mut body: Block) -> Block {
    Checks.visit_block_mut(&mut body);
    body
}

struct Checks;

impl VisitMut for Checks {
    fn visit_expr_mut(&mut self, e: &mut Expr) {
        visit_mut::visit_expr_mut(self, e);
        match e {
            // The other operand has the same type.
            Expr::Binary(b) if matches!(b.op, BinOp::Div(_)) => divides(&mut b.left),
            Expr::Binary(b) if matches!(b.op, BinOp::DivAssign(_)) => divides(&mut b.right),
            Expr::Cast(c) if !is_whole(&c.expr) => {
                let (number, ty) = (bare(&c.expr), &c.ty);
                let span = number.span();
                let check = quote_spanned!(span=> ::sysml_dsl::core_contracts::numbers::fits);
                *c.expr = parse_quote_spanned!(span=> #check::<_, #ty>(#number));
            }
            _ => {}
        }
    }
}

fn divides(number: &mut Expr) {
    let (span, inner) = (number.span(), bare(number));
    *number = parse_quote_spanned!(span=>
        ::sysml_dsl::core_contracts::numbers::divides(#inner)
    );
}

/// Without the parentheses around it, which rustc would call unnecessary around an argument.
fn bare(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(p) => bare(&p.expr),
        e => e,
    }
}

/// `x.floor()`: a cast to a whole number leaves it as it is.
fn is_whole(e: &Expr) -> bool {
    match bare(e) {
        Expr::MethodCall(m) => m.method == "floor" || m.method == "round",
        _ => false,
    }
}
