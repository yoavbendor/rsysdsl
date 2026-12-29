//! Tokenizer for the `.msysml` Hybrid Declarative + Incremental Patch Micro-DSL.

/// One token emitted by [`tokenize`] with its 1-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub kind: Tok,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tok {
    /// Identifier or qualified path (`BatteryPack`, `SysmlStdPower::AcMainsSupply`).
    Ident(String),
    /// String literal without surrounding quotes.
    Str(String),
    /// Raw numeric literal (`0.40`, `1e-3`, `20`).
    Num(String),
    /// Doc comment line text (`/// ...`).
    Doc(String),
    /// Bracketed unit or TBD unit (`[kg]`, `[m/s^2]`, `[TBD("reason")]`).
    Bracket(String),
    /// `->`
    Arrow,
    /// `:>>`
    Redefines,
    /// `:>`
    Subsets,
    /// Single-character punctuation or operator.
    Sym(char),
    /// End of input.
    Eof,
}

pub(crate) fn tokenize(input: &str) -> Result<Vec<Token>, (usize, String)> {
    let mut lexer = Lexer::new(input);
    let mut out = Vec::new();
    while let Some(tok) = lexer.next_token()? {
        out.push(tok);
    }
    out.push(Token {
        kind: Tok::Eof,
        line: lexer.line,
    });
    Ok(out)
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn skip_ws_and_comments(&mut self, out_doc: &mut Option<String>) {
        while let Some(b) = self.peek(0) {
            if b == b'\n' {
                self.line += 1;
                self.pos += 1;
            } else if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && self.peek(1) == Some(b'/') {
                if self.peek(2) == Some(b'/') {
                    self.pos += 3;
                    *out_doc = Some(self.read_to_eol().trim().to_string());
                    return;
                }
                self.pos += 2;
                let _ = self.read_to_eol();
            } else if b == b'#' {
                self.pos += 1;
                let _ = self.read_to_eol();
            } else {
                break;
            }
        }
    }

    fn read_to_eol(&mut self) -> &'a str {
        let start = self.pos;
        while let Some(b) = self.peek(0) {
            if b == b'\n' {
                break;
            }
            self.pos += 1;
        }
        &self.src[start..self.pos]
    }

    fn next_token(&mut self) -> Result<Option<Token>, (usize, String)> {
        let mut doc = None;
        self.skip_ws_and_comments(&mut doc);
        if let Some(text) = doc {
            return Ok(Some(Token {
                kind: Tok::Doc(text),
                line: self.line,
            }));
        }
        let Some(b) = self.peek(0) else {
            return Ok(None);
        };
        let line = self.line;
        let kind = match b {
            b'"' => Tok::Str(self.read_string()?),
            b'[' => Tok::Bracket(self.read_bracket()?),
            b'-' if self.peek(1) == Some(b'>') => {
                self.pos += 2;
                Tok::Arrow
            }
            b':' if self.peek(1) == Some(b'>') && self.peek(2) == Some(b'>') => {
                self.pos += 3;
                Tok::Redefines
            }
            b':' if self.peek(1) == Some(b'>') => {
                self.pos += 2;
                Tok::Subsets
            }
            b'0'..=b'9' => Tok::Num(self.read_number()),
            c if c.is_ascii_alphabetic() || c == b'_' => Tok::Ident(self.read_ident()),
            c => {
                self.pos += 1;
                Tok::Sym(c as char)
            }
        };
        Ok(Some(Token { kind, line }))
    }

    fn read_string(&mut self) -> Result<String, (usize, String)> {
        let start_line = self.line;
        self.pos += 1;
        let mut out = String::new();
        while let Some(b) = self.peek(0) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => out.push(self.read_escape(start_line)?),
                b'\n' => {
                    self.line += 1;
                    out.push('\n');
                }
                _ => {
                    let ch = self.src[self.pos - 1..].chars().next().unwrap_or(' ');
                    self.pos += ch.len_utf8() - 1;
                    out.push(ch);
                }
            }
        }
        Err((start_line, "unterminated string literal".into()))
    }

    fn read_escape(&mut self, line: usize) -> Result<char, (usize, String)> {
        let Some(esc) = self.peek(0) else {
            return Err((line, "unterminated escape sequence".into()));
        };
        self.pos += 1;
        Ok(match esc {
            b'n' => '\n',
            b't' => '\t',
            b'r' => '\r',
            b'"' => '"',
            b'\\' => '\\',
            other => other as char,
        })
    }

    fn read_bracket(&mut self) -> Result<String, (usize, String)> {
        let start_line = self.line;
        self.pos += 1;
        let start = self.pos;
        let mut in_str = false;
        let mut depth = 1usize;
        while let Some(b) = self.peek(0) {
            self.pos += 1;
            if b == b'\n' {
                self.line += 1;
            } else if b == b'"' {
                in_str = !in_str;
            } else if !in_str && b == b'[' {
                depth += 1;
            } else if !in_str && b == b']' {
                depth -= 1;
                if depth == 0 {
                    return Ok(self.src[start..self.pos - 1].trim().to_string());
                }
            }
        }
        Err((start_line, "unterminated `[...]` unit bracket".into()))
    }

    fn read_number(&mut self) -> String {
        let start = self.pos;
        while self
            .peek(0)
            .is_some_and(|b| b.is_ascii_digit() || b == b'_')
        {
            self.pos += 1;
        }
        if self.peek(0) == Some(b'.') && self.peek(1).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
            while self
                .peek(0)
                .is_some_and(|b| b.is_ascii_digit() || b == b'_')
            {
                self.pos += 1;
            }
        }
        if self.peek(0).is_some_and(|b| b == b'e' || b == b'E') {
            self.pos += 1;
            if self.peek(0).is_some_and(|b| b == b'+' || b == b'-') {
                self.pos += 1;
            }
            while self.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        self.src[start..self.pos].replace('_', "")
    }

    fn read_ident(&mut self) -> String {
        let start = self.pos;
        loop {
            while self
                .peek(0)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                self.pos += 1;
            }
            if self.peek(0) == Some(b':')
                && self.peek(1) == Some(b':')
                && self
                    .peek(2)
                    .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            {
                self.pos += 2;
                continue;
            }
            break;
        }
        self.src[start..self.pos].to_string()
    }
}
