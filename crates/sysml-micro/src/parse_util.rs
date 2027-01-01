//! Shared parser cursor and helper parsers for attributes, TBDs, units, and raw expressions.

use sysml_ir::expr::{parse_expr, BinOp, Expr};
use sysml_ir::{BudgetRole, Direction, TbdPhase};

use crate::ast::{AttrDecl, AttrValue, TbdSpec, UnitSpec};
use crate::lexer::{Tok, Token};
use crate::source_map::{DefSpan, SourceMap};

pub(crate) struct Cursor {
    tokens: Vec<Token>,
    pub pos: usize,
    /// The packages around the current token.
    pub path: Vec<String>,
    defs: Vec<DefSpan>,
}

impl Cursor {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            path: Vec::new(),
            defs: Vec::new(),
        }
    }

    /// Records that the definition `name` of the current package began at token `start` and ends here.
    pub fn defined(&mut self, name: &str, start: usize) {
        let path = self.path.iter().map(String::as_str).chain([name]);
        self.defs.push(DefSpan {
            path: path.collect::<Vec<_>>().join("::"),
            start,
            end: self.pos,
        });
    }

    pub fn into_source_map(self) -> SourceMap {
        SourceMap {
            tokens: self.tokens,
            defs: self.defs,
        }
    }

    pub fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token present"))
    }

    pub fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub fn line(&self) -> usize {
        self.peek().line
    }

    pub fn err<T>(&self, msg: impl Into<String>) -> Result<T, (usize, String)> {
        Err((self.line(), msg.into()))
    }

    pub fn at_eof(&self) -> bool {
        matches!(self.peek().kind, Tok::Eof)
    }

    pub fn at_sym(&self, ch: char) -> bool {
        matches!(self.peek().kind, Tok::Sym(c) if c == ch)
    }

    pub fn at_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, Tok::Ident(s) if s == kw)
    }

    /// `kw` with a name after it. So `step = step + 1.0` is still about a value named `step`.
    pub fn eat_kw_before_name(&mut self, kw: &str) -> bool {
        let next = self.tokens.get(self.pos + 1).map(|t| &t.kind);
        matches!(next, Some(Tok::Ident(_))) && self.eat_kw(kw)
    }

    pub fn eat_sym(&mut self, ch: char) -> bool {
        if self.at_sym(ch) {
            self.bump();
            true
        } else {
            false
        }
    }

    pub fn eat_kw(&mut self, kw: &str) -> bool {
        if self.at_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    pub fn expect_sym(&mut self, ch: char) -> Result<(), (usize, String)> {
        if self.eat_sym(ch) {
            Ok(())
        } else {
            self.err(format!("expected `{ch}`, found {:?}", self.peek().kind))
        }
    }

    pub fn expect_ident(&mut self) -> Result<String, (usize, String)> {
        match self.peek().kind.clone() {
            Tok::Ident(s) => {
                self.bump();
                Ok(s)
            }
            _ => self.err(format!("expected identifier, found {:?}", self.peek().kind)),
        }
    }

    pub fn expect_str(&mut self) -> Result<String, (usize, String)> {
        match self.peek().kind.clone() {
            Tok::Str(s) => {
                self.bump();
                Ok(s)
            }
            _ => self.err(format!(
                "expected string literal, found {:?}",
                self.peek().kind
            )),
        }
    }

    pub fn take_docs(&mut self) -> Option<String> {
        let mut lines = Vec::new();
        while let Tok::Doc(text) = &self.peek().kind {
            lines.push(text.clone());
            self.bump();
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    pub fn eat_semi(&mut self) {
        let _ = self.eat_sym(';');
    }
}

pub(crate) fn parse_specializes(c: &mut Cursor) -> Result<Vec<String>, (usize, String)> {
    let mut out = Vec::new();
    if matches!(c.peek().kind, Tok::Subsets) {
        c.bump();
        out.push(c.expect_ident()?);
        while c.eat_sym(',') {
            out.push(c.expect_ident()?);
        }
    }
    Ok(out)
}

pub(crate) fn parse_ident_list(c: &mut Cursor) -> Result<Vec<String>, (usize, String)> {
    let Tok::Bracket(raw) = c.peek().kind.clone() else {
        return c.err(format!("expected `[`, found {:?}", c.peek().kind));
    };
    c.bump();
    let names = raw.split(',').map(str::trim).filter(|s| !s.is_empty());
    Ok(names.map(String::from).collect())
}

pub(crate) fn parse_tbd_args(c: &mut Cursor) -> Result<TbdSpec, (usize, String)> {
    c.expect_sym('(')?;
    let mut reason = String::new();
    let mut owner = None;
    let mut resolve_by = TbdPhase::default();
    let mut raw_phase = None;
    while !c.at_sym(')') && !c.at_eof() {
        if let Tok::Str(s) = c.peek().kind.clone() {
            reason = s;
            c.bump();
        } else {
            let key = c.expect_ident()?;
            c.expect_sym(':')?;
            match key.as_str() {
                "reason" => reason = c.expect_str()?,
                "owner" => owner = Some(c.expect_str()?),
                "by" | "resolve_by" => {
                    let phase = match c.peek().kind.clone() {
                        Tok::Ident(s) | Tok::Str(s) => {
                            c.bump();
                            s
                        }
                        _ => return c.err("expected phase name after `by:`"),
                    };
                    resolve_by = TbdPhase::parse(&phase).unwrap_or_default();
                    raw_phase = Some(phase);
                }
                other => return c.err(format!("unknown TBD option `{other}`")),
            }
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    Ok(TbdSpec {
        reason,
        owner,
        resolve_by,
        raw_phase,
    })
}

pub(crate) fn parse_unit_bracket(raw: &str) -> Result<UnitSpec, (usize, String)> {
    let trimmed = raw.trim();
    if trimmed == "1" {
        return Ok(UnitSpec::Dimensionless);
    }
    if let Some(inner) = trimmed.strip_prefix("TBD") {
        let mut sub = Cursor::new(crate::lexer::tokenize(inner)?);
        return Ok(UnitSpec::Tbd(parse_tbd_args(&mut sub)?));
    }
    Ok(UnitSpec::Symbol(trimmed.to_string()))
}

pub(crate) fn parse_opt_unit(c: &mut Cursor) -> Result<Option<UnitSpec>, (usize, String)> {
    match c.peek().kind.clone() {
        Tok::Bracket(raw) => {
            c.bump();
            Ok(Some(parse_unit_bracket(&raw)?))
        }
        _ => Ok(None),
    }
}

pub(crate) fn parse_raw_expr(c: &mut Cursor, stops: &[char]) -> Result<String, (usize, String)> {
    parse_expr_inner(c, stops, true, false)
}

pub(crate) fn parse_calc_expr(c: &mut Cursor, stops: &[char]) -> Result<String, (usize, String)> {
    parse_expr_inner(c, stops, false, false)
}

/// An expression that a statement of a block ends with: it can have units in it, and it ends where
/// the next line begins with something else.
pub(crate) fn parse_calc_let_expr(
    c: &mut Cursor,
    stops: &[char],
) -> Result<String, (usize, String)> {
    parse_expr_inner(c, stops, false, true)
}

fn is_expr_cont(tok: &Tok, is_prev: bool) -> bool {
    match tok {
        Tok::Sym(
            '+' | '-' | '*' | '/' | ',' | '?' | ':' | '<' | '>' | '=' | '!' | '&' | '|' | '.',
        ) => true,
        Tok::Ident(kw) => {
            matches!(kw.as_str(), "and" | "or" | "then" | "else")
                || is_prev && matches!(kw.as_str(), "not" | "if")
        }
        _ => false,
    }
}

fn parse_expr_inner(
    c: &mut Cursor,
    stops: &[char],
    stop_on_bracket: bool,
    stop_on_newline: bool,
) -> Result<String, (usize, String)> {
    let mut parts: Vec<String> = Vec::new();
    let mut paren = 0usize;
    let mut prev: Option<(usize, Tok)> = None;
    while !c.at_eof() {
        if paren == 0 && stops.iter().any(|s| c.at_sym(*s)) {
            break;
        }
        if paren == 0 && matches!(c.peek().kind, Tok::Doc(_)) {
            break;
        }
        if paren == 0 && is_next_statement(&c.peek().kind, prev.as_ref()) {
            break;
        }
        if stop_on_bracket && paren == 0 && matches!(c.peek().kind, Tok::Bracket(_)) {
            break;
        }
        if paren == 0 && c.at_sym('@') {
            break;
        }
        if stop_on_newline && paren == 0 {
            if let Some((pline, ptok)) = &prev {
                if c.line() > *pline
                    && !is_expr_cont(ptok, true)
                    && !is_expr_cont(&c.peek().kind, false)
                {
                    break;
                }
            }
        }
        match c.peek().kind.clone() {
            Tok::Sym('(') => paren += 1,
            Tok::Sym(')') if paren > 0 => paren -= 1,
            Tok::Sym(')') => break,
            Tok::Arrow => break,
            _ => {}
        }
        let tok = c.bump();
        parts.push(tok_text(&tok.kind));
        prev = Some((tok.line, tok.kind));
    }
    Ok(join_expr_tokens(&parts))
}

/// `a and b` for `a && b`, but not in a text in quotes.
pub(crate) fn normalize_bool_ops(expr: &str) -> String {
    let mut out = expr.to_string();
    for (sign, word) in [("&&", "and"), ("||", "or")] {
        let parts = out.split('"').enumerate().map(|(i, part)| match i % 2 {
            // `join_expr_tokens` puts a space around each sign, but not before a `(`.
            0 => part
                .replace(&format!("{sign}("), &format!("{word} ("))
                .replace(sign, word),
            _ => part.to_string(),
        });
        out = parts.collect::<Vec<_>>().join("\"");
    }
    out
}

pub(crate) fn parse_opt_mult(c: &mut Cursor) -> Option<sysml_ir::Multiplicity> {
    let Tok::Bracket(raw) = c.peek().kind.clone() else {
        return None;
    };
    c.bump();
    let t = raw.trim();
    if let Some((lo, hi)) = t.split_once("..") {
        Some(sysml_ir::Multiplicity {
            lower: Some(lo.trim().to_string()),
            upper: hi.trim().to_string(),
        })
    } else {
        Some(sysml_ir::Multiplicity {
            lower: None,
            upper: t.to_string(),
        })
    }
}

/// Whether `tok` is a word that begins something else, after an expression that is complete. Where
/// an operand has to stand, `on` is the name of a value.
fn is_next_statement(tok: &Tok, prev: Option<&(usize, Tok)>) -> bool {
    let needs_operand = prev.is_none_or(|(_, p)| is_expr_cont(p, true));
    matches!(tok, Tok::Ident(kw) if !needs_operand && is_stmt_stop_kw(kw))
}

fn is_stmt_stop_kw(kw: &str) -> bool {
    matches!(
        kw,
        "when"
            | "entry"
            | "do"
            | "exit"
            | "effect"
            | "from"
            | "to"
            | "default"
            | "on"
            | "mode"
            | "after"
            | "initial"
            | "attr"
            | "require"
            | "exposes"
            | "logic"
            | "logic_rule"
            | "logic_fact"
            | "part"
            | "port"
            | "connect"
            | "satisfy"
            | "perform"
            | "exhibit"
            | "alloc"
            | "allocate"
            | "flow"
            | "bind"
            | "timeslice"
            | "snapshot"
            | "let"
            | "verifies"
            | "assert"
    )
}

pub(crate) fn tok_text(tok: &Tok) -> String {
    match tok {
        Tok::Ident(s) | Tok::Num(s) => s.clone(),
        Tok::Str(s) => format!("\"{s}\""),
        Tok::Bracket(s) => format!("[{s}]"),
        Tok::Arrow => "->".into(),
        Tok::Redefines => ":>>".into(),
        Tok::Subsets => ":>".into(),
        Tok::Sym(ch) => ch.to_string(),
        Tok::Doc(_) | Tok::Eof => String::new(),
    }
}

fn join_expr_tokens(parts: &[String]) -> String {
    let mut out = String::new();
    let before = std::iter::once("").chain(parts.iter().map(String::as_str));
    for (prev, p) in before.zip(parts) {
        // `sqrt(x)`, but `a and (b or c)`.
        let is_word = matches!(prev, "and" | "or" | "not" | "if" | "then" | "else");
        let is_joined = match p.as_str() {
            "." | ")" | "," => true,
            "(" => !is_word,
            "=" => matches!(prev, "=" | "!" | "<" | ">"),
            "&" | "|" => prev == p,
            _ => false,
        };
        if !is_joined && !matches!(prev, "" | "." | "(") {
            out.push(' ');
        }
        out.push_str(p);
    }
    out
}

/// Whether a formula does not end before `token`.
fn goes_on(token: &Tok) -> bool {
    match token {
        Tok::Sym(sign) => "+-*/<>=!&|?".contains(*sign),
        Tok::Ident(word) => matches!(word.as_str(), "and" | "or" | "then" | "else"),
        _ => false,
    }
}

/// The unit of the value of `name`, which ends with it.
fn parse_last_unit(c: &mut Cursor, name: &str) -> Result<Option<UnitSpec>, (usize, String)> {
    let unit = parse_opt_unit(c)?;
    if unit.is_some() && goes_on(&c.peek().kind) {
        return c.err(format!(
            "the value of `{name}` goes on after its unit: write `attr {name} = (1.0 [kg] + 2.0 [kg]) [kg]`"
        ));
    }
    Ok(unit)
}

pub(crate) fn parse_attr_decl(
    c: &mut Cursor,
    direction: Option<Direction>,
    doc: Option<String>,
) -> Result<AttrDecl, (usize, String)> {
    let redefines = matches!(c.peek().kind, Tok::Redefines);
    if redefines {
        c.bump();
    }
    let name = c.expect_ident()?;
    let type_name = if c.eat_sym(':') {
        Some(c.expect_ident()?)
    } else {
        None
    };
    let mut value = AttrValue::None;
    if c.eat_sym('=') {
        value = match type_name.as_deref() {
            Some("Boolean") => parse_truth(c)?,
            Some(_) => parse_attr_value(c)?,
            None => parse_untyped(c)?,
        };
    }
    let unit = parse_last_unit(c, &name)?;
    let (mut custom_unit, mut budget_role, mut budget_aggregate, mut is_evidence) =
        (None, None, false, false);
    parse_attr_tags(
        c,
        &mut custom_unit,
        &mut budget_role,
        &mut budget_aggregate,
        &mut is_evidence,
    )?;
    if c.eat_kw("default") {
        let def_val = parse_raw_expr(c, &[';', '}', ','])?;
        if let AttrValue::Tbd(spec) = value {
            value = AttrValue::TbdWithDefault(spec, def_val);
        } else {
            value = AttrValue::Expr(def_val);
        }
    }
    c.eat_semi();
    Ok(AttrDecl {
        name,
        redefines,
        direction,
        is_private: false,
        type_name,
        value,
        unit,
        custom_unit,
        budget_role,
        budget_aggregate,
        is_evidence,
        doc,
    })
}

/// `attr x`, `out attr x` or `private attr x`; none, and nothing is read, if something else follows.
pub(crate) fn parse_opt_attr(
    c: &mut Cursor,
    doc: &Option<String>,
) -> Result<Option<AttrDecl>, (usize, String)> {
    let saved = c.pos;
    let is_private = c.eat_kw("private");
    let direction = match is_private {
        true => None,
        false if c.eat_kw("out") => Some(Direction::Out),
        false if c.eat_kw("in") => Some(Direction::In),
        false => c.eat_kw("inout").then_some(Direction::InOut),
    };
    if !c.eat_kw("attr") {
        c.pos = saved;
        return Ok(None);
    }
    let mut attr = parse_attr_decl(c, direction, doc.clone())?;
    attr.is_private = is_private;
    Ok(Some(attr))
}

/// The value of an attribute that says no type: a comparison is true or false.
fn parse_untyped(c: &mut Cursor) -> Result<AttrValue, (usize, String)> {
    let start = c.pos;
    if let Ok(AttrValue::Expr(e)) = parse_truth(c) {
        if is_truth(&e) {
            return Ok(AttrValue::Expr(e));
        }
    }
    c.pos = start;
    parse_attr_value(c)
}

/// Whether `value` is meant to be true or false: `m > 2.0 [kg]`, `not ready`.
pub(crate) fn is_truth(value: &str) -> bool {
    fn is(e: &Expr) -> bool {
        match e {
            Expr::Bool(_) | Expr::Not(_) => true,
            Expr::Bin(op, ..) => !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div),
            // With a number on one side it is refused as such.
            Expr::If(_, a, b) => is(a) || is(b),
            _ => false,
        }
    }
    parse_expr(value).is_ok_and(|e| is(&e))
}

/// What is true or false has no unit: in `mass > 2.0 [kg]` it is that of the number.
fn parse_truth(c: &mut Cursor) -> Result<AttrValue, (usize, String)> {
    let start = c.pos;
    if c.eat_kw("TBD") {
        c.pos = start;
        return parse_attr_value(c);
    }
    let expr = parse_calc_expr(c, &[';', '}', ','])?;
    if expr.trim().is_empty() {
        return c.err("no value after `=`: write `true`, `false`, or a comparison");
    }
    Ok(AttrValue::Expr(expr))
}

pub(crate) fn parse_attr_value(c: &mut Cursor) -> Result<AttrValue, (usize, String)> {
    if c.eat_kw("TBD") {
        let spec = parse_tbd_args(c)?;
        return Ok(AttrValue::Tbd(spec));
    }
    let expr = parse_raw_expr(c, &[';', '}', ','])?;
    if expr.trim().is_empty() {
        return c.err("no value after `=`: write a number, or `TBD(\"why it is open\")`");
    }
    if expr.contains('"') && matches!(c.peek().kind, Tok::Bracket(_)) {
        return c.err(format!(
            "the text {expr} has no unit: write a number, or `TBD(...)` before it"
        ));
    }
    Ok(AttrValue::Expr(expr))
}

fn parse_attr_tags(
    c: &mut Cursor,
    custom_unit: &mut Option<String>,
    budget_role: &mut Option<BudgetRole>,
    budget_aggregate: &mut bool,
    is_evidence: &mut bool,
) -> Result<(), (usize, String)> {
    while c.eat_sym('@') {
        let tag = c.expect_ident()?;
        match tag.as_str() {
            "evidence" => *is_evidence = true,
            "aggregate" => *budget_aggregate = true,
            "custom_unit" => {
                c.expect_sym('(')?;
                *custom_unit = Some(c.expect_str()?);
                c.expect_sym(')')?;
            }
            "role" | "budget" => {
                c.expect_sym('(')?;
                let r = c.expect_ident()?;
                *budget_role = BudgetRole::parse(&r);
                if budget_role.is_none() {
                    return c.err(format!("unknown budget role `{r}`"));
                }
                if c.eat_sym(',') && c.eat_kw("aggregate") {
                    *budget_aggregate = true;
                }
                c.expect_sym(')')?;
            }
            other => return c.err(format!("unknown attribute tag `@{other}`")),
        }
    }
    Ok(())
}

pub(crate) fn parse_opt_tbd_tag(c: &mut Cursor) -> Result<Option<TbdSpec>, (usize, String)> {
    if c.at_sym('@') {
        let saved = c.pos;
        c.bump();
        if c.eat_kw("tbd") || c.eat_kw("TBD") {
            return Ok(Some(parse_tbd_args(c)?));
        }
        c.pos = saved;
    }
    Ok(None)
}
