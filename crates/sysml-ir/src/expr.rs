//! The expressions of a model: constraints, calc bodies, derived values, guards.
//!
//! # Grammar (lowest to highest precedence)
//!
//! ```text
//! expr    := 'if' or ('?' | 'then') expr 'else' expr | or
//! or      := and (('or' | '|') and)*
//! and     := eq (('and' | '&') eq)*
//! eq      := rel (('==' | '!=') rel)*
//! rel     := add (('<' | '<=' | '>' | '>=') add)?
//! add     := mul (('+' | '-') mul)*
//! mul     := unary (('*' | '/') unary)*
//! unary   := ('-' | '+' | 'not' | '!') unary | postfix
//! postfix := primary ('[' unit ']')?
//! primary := number | 'true' | 'false' | string | '(' expr ')' | expr-starting-with-'if'
//!          | name ('.' name)*  | name '(' (expr (',' expr)*)? ')'
//! name    := identifier | 'quoted name'
//! ```
//!
//! `if c ? a else b` is what the transpiler emits for a Rust `if c { a } else { b }`;
//! `if c then a else b` is accepted as well.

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
    /// Numeric literal; `int` when written without `.` or exponent.
    Num {
        value: f64,
        int: bool,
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
    Num(f64, bool),
    Str(String),
    Name(String),
    /// Keyword or operator.
    Sym(&'static str),
    Unit(String),
}

fn lex(src: &str) -> Result<Vec<(usize, Tok)>, ParseError> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    let err = |offset: usize, m: &str| ParseError {
        offset,
        message: m.to_string(),
    };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c.is_ascii_digit() || (c == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            let mut int = true;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i < b.len() && b[i] == b'.' && !(i + 1 < b.len() && b[i + 1] == b'.') {
                int = false;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    int = false;
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &src[start..i];
            let v: f64 = text.parse().map_err(|_| err(start, "bad number"))?;
            out.push((start, Tok::Num(v, int)));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            // `RealFunctions::max` is one name.
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b':')) {
                i += 1;
            }
            let word = &src[start..i];
            let tok = match word {
                "and" => Tok::Sym("and"),
                "or" => Tok::Sym("or"),
                "not" => Tok::Sym("not"),
                "if" => Tok::Sym("if"),
                "then" => Tok::Sym("then"),
                "else" => Tok::Sym("else"),
                "true" => Tok::Sym("true"),
                "false" => Tok::Sym("false"),
                _ => Tok::Name(word.to_string()),
            };
            out.push((start, tok));
            continue;
        }
        if c == b'\'' {
            i += 1;
            let s0 = i;
            while i < b.len() && b[i] != b'\'' {
                i += 1;
            }
            if i >= b.len() {
                return Err(err(start, "unterminated quoted name"));
            }
            out.push((start, Tok::Name(src[s0..i].to_string())));
            i += 1;
            continue;
        }
        if c == b'"' {
            i += 1;
            let mut s = String::new();
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                }
                s.push(b[i] as char);
                i += 1;
            }
            if i >= b.len() {
                return Err(err(start, "unterminated string"));
            }
            i += 1;
            out.push((start, Tok::Str(s)));
            continue;
        }
        if c == b'[' {
            let close = src[i..]
                .find(']')
                .ok_or_else(|| err(start, "unterminated unit `[...`"))?;
            out.push((start, Tok::Unit(src[i + 1..i + close].trim().to_string())));
            i += close + 1;
            continue;
        }
        let two = if i + 1 < b.len() { &src[i..i + 2] } else { "" };
        let sym: &'static str = match two {
            "<=" => "<=",
            ">=" => ">=",
            "==" => "==",
            "!=" => "!=",
            "&&" => "and",
            "||" => "or",
            _ => match c {
                b'+' => "+",
                b'-' => "-",
                b'*' => "*",
                b'/' => "/",
                b'<' => "<",
                b'>' => ">",
                b'(' => "(",
                b')' => ")",
                b',' => ",",
                b'.' => ".",
                b'?' => "?",
                b'!' => "not",
                b'&' => "and",
                b'|' => "or",
                _ => return Err(err(start, &format!("unexpected character `{}`", c as char))),
            },
        };
        i += if matches!(two, "<=" | ">=" | "==" | "!=" | "&&" | "||") {
            2
        } else {
            1
        };
        out.push((start, Tok::Sym(sym)));
    }
    Ok(out)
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
        let l = self.add()?;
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
        let r = self.add()?;
        Ok(Expr::Bin(op, Box::new(l), Box::new(r)))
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
        if self.eat("true") {
            return Ok(Expr::Bool(true));
        }
        if self.eat("false") {
            return Ok(Expr::Bool(false));
        }
        match self.peek().cloned() {
            Some(Tok::Num(v, int)) => {
                self.pos += 1;
                Ok(Expr::Num { value: v, int })
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Str(s))
            }
            Some(Tok::Name(n)) => {
                self.pos += 1;
                if self.eat("(") {
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.expr()?);
                            if self.eat(")") {
                                break;
                            }
                            self.expect(",")?;
                        }
                    }
                    return Ok(Expr::Call(n, args));
                }
                let mut path = vec![n];
                while self.eat(".") {
                    match self.peek().cloned() {
                        Some(Tok::Name(m)) => {
                            self.pos += 1;
                            path.push(m);
                        }
                        _ => return Err(self.error("expected a name after `.`")),
                    }
                }
                Ok(Expr::Ref(path))
            }
            _ => Err(self.error("expected an operand")),
        }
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
        Expr::Num { value, int } => {
            if *int {
                format!("{value:.0}")
            } else {
                format!("{value}")
            }
        }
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
    }
}
