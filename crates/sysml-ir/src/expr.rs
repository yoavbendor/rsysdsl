//! The expressions of a model: constraints, calc bodies, derived values, guards.
//!
//! # Grammar (lowest to highest precedence)
//!
//! ```text
//! expr    := 'if' or ('?' | 'then') expr 'else' expr | or
//! or      := and (('or' | '|') and)*
//! and     := eq (('and' | '&') eq)*
//! eq      := rel (('==' | '!=') rel)*
//! rel     := range (('<' | '<=' | '>' | '>=') range)?
//! range   := add ('..' add)?
//! add     := mul (('+' | '-') mul)*
//! mul     := unary (('*' | '/') unary)*
//! unary   := ('-' | '+' | 'not' | '!') unary | postfix
//! postfix := primary ('[' unit ']')?
//! primary := number | 'true' | 'false' | string | '(' expr ')' | expr-starting-with-'if'
//!          | name ('.' name)*  | name '(' (expr (',' expr)*)? ')'
//!          | 'new' name '(' (name '=' expr (',' name '=' expr)*)? ')'
//! name    := simple ('::' simple)*
//! simple  := identifier | 'quoted name'
//! ```
//!
//! `if c ? a else b` is what the transpiler emits for a Rust `if c { a } else { b }`;
//! `if c then a else b` is accepted as well.

use crate::names::unquoted;

/// Binary operators of the subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }
}

/// Parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num {
        value: f64,
        /// As written: `170.0`, `3.5E-2`.
        text: String,
    },
    Bool(bool),
    Str(String),
    /// Attribute reference, plain (`maxPower`) or dotted (`motor.ratedPower`).
    Ref(Vec<String>),
    /// Literal or expression with a unit suffix (`170.0 [W]`).
    WithUnit(Box<Expr>, String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Call of a `calc def` present in the IR.
    Call(String, Vec<Expr>),
    /// `1..n`: what a `for` counts over.
    Range(Box<Expr>, Box<Expr>),
    /// `new Beep(volume = 1.0)`: an item to send.
    New(String, Vec<(String, Expr)>),
}

impl Expr {
    /// The expressions that it is made of.
    pub fn parts(&self) -> Vec<&Expr> {
        match self {
            Expr::Num { .. } | Expr::Bool(_) | Expr::Str(_) | Expr::Ref(_) => Vec::new(),
            Expr::WithUnit(e, _) | Expr::Neg(e) | Expr::Not(e) => vec![e],
            Expr::Bin(_, a, b) | Expr::Range(a, b) => vec![a, b],
            Expr::If(c, a, b) => vec![c, a, b],
            Expr::Call(_, args) => args.iter().collect(),
            Expr::New(_, args) => args.iter().map(|(_, e)| e).collect(),
        }
    }
}

/// A syntax error, with the byte offset where it was detected.
#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub offset: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "at byte {}: {}", self.offset, self.message)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64, String),
    Str(String),
    Name(String),
    /// Keyword or operator.
    Sym(&'static str),
    Unit(String),
}

/// Words that are not names.
pub(crate) const KEYWORDS: [&str; 9] = [
    "and", "or", "not", "if", "then", "else", "true", "false", "new",
];

/// The length of the name at the start of `text`: `load`, `Left::Motor`, `'LM-5'`. 0 if none.
pub(crate) fn name_len(text: &str) -> usize {
    let starts = |c: char| c == '\'' || c == '_' || c.is_alphabetic();
    let mut end = 0;
    while text[end..].starts_with(starts) {
        end += match text[end..].strip_prefix('\'') {
            Some(rest) => rest.find('\'').map_or(text.len() - end, |i| i + 2),
            None => word_len(&text[end..]),
        };
        match text[end..].strip_prefix("::") {
            Some(rest) if rest.starts_with(starts) => end += 2,
            _ => break,
        }
    }
    end
}

pub(crate) fn word_len(text: &str) -> usize {
    let part = |c: char| c == '_' || c.is_alphanumeric();
    text.find(|c| !part(c)).unwrap_or(text.len())
}

/// The length of the number at the start of `text`: `12`, `1.`, `.5`, `2.5E-3`; of `1..n` only the
/// `1`. 0 if none.
fn number_len(text: &str) -> usize {
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    let mut end = digits(text);
    let fraction = text[end..].strip_prefix('.');
    if let Some(rest) = fraction.filter(|rest| !rest.starts_with('.')) {
        if end + digits(rest) == 0 {
            return 0;
        }
        end += 1 + digits(rest);
    }
    if let (1.., Some(rest)) = (end, text[end..].strip_prefix(['e', 'E'])) {
        let power = rest.strip_prefix(['+', '-']).unwrap_or(rest);
        if digits(power) > 0 {
            end = text.len() - power.len() + digits(power);
        }
    }
    end
}

/// The string that starts `text` with its quote, and its length there. `None`: it does not end.
fn string(text: &str) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = text.char_indices().skip(1);
    loop {
        match chars.next()? {
            (end, '"') => return Some((out, end + 1)),
            (_, '\\') => out.push(chars.next()?.1),
            (_, c) => out.push(c),
        }
    }
}

/// How an operator is written, and what it is; the longer ones first.
const OPERATORS: [(&str, &str); 22] = [
    ("<=", "<="),
    (">=", ">="),
    ("==", "=="),
    ("!=", "!="),
    ("..", ".."),
    ("&&", "and"),
    ("||", "or"),
    ("+", "+"),
    ("-", "-"),
    ("*", "*"),
    ("/", "/"),
    ("<", "<"),
    (">", ">"),
    ("=", "="),
    ("(", "("),
    (")", ")"),
    (",", ","),
    (".", "."),
    ("?", "?"),
    ("!", "not"),
    ("&", "and"),
    ("|", "or"),
];

/// The first token of `text`, which does not start with a space, and its length.
fn token(text: &str) -> Result<(Tok, usize), String> {
    let number = &text[..number_len(text)];
    if !number.is_empty() {
        let value = number.parse().map_err(|_| "bad number")?;
        return Ok((Tok::Num(value, number.to_string()), number.len()));
    }
    let name = &text[..name_len(text)];
    if !name.is_empty() {
        if name.matches('\'').count() % 2 == 1 {
            return Err("unterminated quoted name".into());
        }
        let keyword = KEYWORDS.iter().find(|k| **k == name);
        let tok = keyword.map_or_else(|| Tok::Name(unquoted(name)), |k| Tok::Sym(k));
        return Ok((tok, name.len()));
    }
    if text.starts_with('"') {
        let (value, len) = string(text).ok_or("unterminated string")?;
        return Ok((Tok::Str(value), len));
    }
    if let Some(rest) = text.strip_prefix('[') {
        let unit = rest.split_once(']').ok_or("unterminated unit `[...`")?.0;
        return Ok((Tok::Unit(unit.trim().to_string()), unit.len() + 2));
    }
    let operator = OPERATORS.iter().find(|(sign, _)| text.starts_with(sign));
    let (sign, is) = operator.ok_or_else(|| {
        let c = text.chars().next().unwrap_or(' ');
        format!("unexpected character `{c}`")
    })?;
    Ok((Tok::Sym(is), sign.len()))
}

fn lex(src: &str) -> Result<Vec<(usize, Tok)>, ParseError> {
    let mut out = Vec::new();
    let mut rest = src;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if rest.is_empty() {
            return Ok(out);
        }
        let offset = src.len() - rest.len();
        let (tok, len) = token(rest).map_err(|message| ParseError { offset, message })?;
        out.push((offset, tok));
        rest = &rest[len..];
    }
}

struct Parser {
    toks: Vec<(usize, Tok)>,
    pos: usize,
    len: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|(_, t)| t)
    }
    fn offset(&self) -> usize {
        self.toks.get(self.pos).map(|(o, _)| *o).unwrap_or(self.len)
    }
    fn is(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.is(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), ParseError> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.error(&format!("expected `{s}`")))
        }
    }
    fn error(&self, m: &str) -> ParseError {
        ParseError {
            offset: self.offset(),
            message: match self.peek() {
                Some(t) => format!("{m}, found {t:?}"),
                None => format!("{m}, found end of expression"),
            },
        }
    }

    fn expr(&mut self) -> Result<Expr, ParseError> {
        if self.eat("if") {
            let cond = self.or()?;
            if !(self.eat("?") || self.eat("then")) {
                return Err(self.error("expected `?` or `then` after `if` condition"));
            }
            let then = self.expr()?;
            self.expect("else")?;
            let els = self.expr()?;
            return Ok(Expr::If(Box::new(cond), Box::new(then), Box::new(els)));
        }
        self.or()
    }

    fn or(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.and()?;
        while self.eat("or") {
            let r = self.and()?;
            l = Expr::Bin(BinOp::Or, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.eq()?;
        while self.eat("and") {
            let r = self.eq()?;
            l = Expr::Bin(BinOp::And, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn eq(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.rel()?;
        loop {
            let op = if self.eat("==") {
                BinOp::Eq
            } else if self.eat("!=") {
                BinOp::Ne
            } else {
                return Ok(l);
            };
            let r = self.rel()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn rel(&mut self) -> Result<Expr, ParseError> {
        let l = self.range()?;
        let op = if self.eat("<=") {
            BinOp::Le
        } else if self.eat(">=") {
            BinOp::Ge
        } else if self.eat("<") {
            BinOp::Lt
        } else if self.eat(">") {
            BinOp::Gt
        } else {
            return Ok(l);
        };
        let r = self.range()?;
        Ok(Expr::Bin(op, Box::new(l), Box::new(r)))
    }

    fn range(&mut self) -> Result<Expr, ParseError> {
        let from = self.add()?;
        if !self.eat("..") {
            return Ok(from);
        }
        Ok(Expr::Range(Box::new(from), Box::new(self.add()?)))
    }

    fn add(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.mul()?;
        loop {
            let op = if self.eat("+") {
                BinOp::Add
            } else if self.eat("-") {
                BinOp::Sub
            } else {
                return Ok(l);
            };
            let r = self.mul()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn mul(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.unary()?;
        loop {
            let op = if self.eat("*") {
                BinOp::Mul
            } else if self.eat("/") {
                BinOp::Div
            } else {
                return Ok(l);
            };
            let r = self.unary()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("not") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        let p = self.primary()?;
        if let Some(Tok::Unit(u)) = self.peek().cloned() {
            self.pos += 1;
            return Ok(Expr::WithUnit(Box::new(p), u));
        }
        Ok(p)
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        if self.is("if") {
            return self.expr();
        }
        if self.eat("(") {
            let e = self.expr()?;
            self.expect(")")?;
            return Ok(e);
        }
        if self.eat("new") {
            let item = self.name("after `new`")?;
            return Ok(Expr::New(item, self.arguments(Self::named_value)?));
        }
        if self.eat("true") {
            return Ok(Expr::Bool(true));
        }
        if self.eat("false") {
            return Ok(Expr::Bool(false));
        }
        match self.peek().cloned() {
            Some(Tok::Num(value, text)) => {
                self.pos += 1;
                Ok(Expr::Num { value, text })
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Str(s))
            }
            Some(Tok::Name(n)) => {
                self.pos += 1;
                if self.is("(") {
                    return Ok(Expr::Call(n, self.arguments(Self::expr)?));
                }
                let mut path = vec![n];
                while self.eat(".") {
                    path.push(self.name("after `.`")?);
                }
                Ok(Expr::Ref(path))
            }
            _ => Err(self.error("expected an operand")),
        }
    }

    fn name(&mut self, place: &str) -> Result<String, ParseError> {
        let Some(Tok::Name(name)) = self.peek().cloned() else {
            return Err(self.error(&format!("expected a name {place}")));
        };
        self.pos += 1;
        Ok(name)
    }

    /// What is in `(…, …)`.
    fn arguments<T>(
        &mut self,
        mut one: impl FnMut(&mut Self) -> Result<T, ParseError>,
    ) -> Result<Vec<T>, ParseError> {
        let mut args = Vec::new();
        self.expect("(")?;
        while !self.eat(")") {
            if !args.is_empty() {
                self.expect(",")?;
            }
            args.push(one(self)?);
        }
        Ok(args)
    }

    fn named_value(&mut self) -> Result<(String, Expr), ParseError> {
        let name = self.name("before `=`")?;
        self.expect("=")?;
        Ok((name, self.expr()?))
    }
}

/// Parse one expression of the subset (the whole string must be consumed).
pub fn parse_expr(src: &str) -> Result<Expr, ParseError> {
    let toks = lex(src)?;
    let mut p = Parser {
        toks,
        pos: 0,
        len: src.len(),
    };
    let e = p.expr()?;
    if p.pos != p.toks.len() {
        return Err(p.error("unexpected trailing input"));
    }
    Ok(e)
}

/// Render an expression back to SysML text (diagnostics; parenthesised where needed).
pub fn render(e: &Expr) -> String {
    match e {
        Expr::Num { value, .. } => value.to_string(),
        Expr::Bool(b) => b.to_string(),
        Expr::Str(s) => format!("\"{s}\""),
        Expr::Ref(p) => p.join("."),
        Expr::WithUnit(x, u) => format!("{} [{u}]", render(x)),
        Expr::Neg(x) => format!("-{}", render(x)),
        Expr::Not(x) => format!("not {}", render(x)),
        Expr::Bin(op, l, r) => format!("({} {} {})", render(l), op.symbol(), render(r)),
        Expr::If(c, t, f) => format!("(if {} ? {} else {})", render(c), render(t), render(f)),
        Expr::Call(n, a) => format!(
            "{n}({})",
            a.iter().map(render).collect::<Vec<_>>().join(", ")
        ),
        Expr::Range(a, b) => format!("{}..{}", render(a), render(b)),
        Expr::New(item, values) => {
            let value = |(name, e): &(String, Expr)| format!("{name} = {}", render(e));
            let values: Vec<String> = values.iter().map(value).collect();
            format!("new {item}({})", values.join(", "))
        }
    }
}

#[cfg(test)]
mod tests;
