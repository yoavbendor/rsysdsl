//! Tokenizer for the `.msysml` Hybrid Declarative + Incremental Patch Micro-DSL.

/// One token emitted by [`tokenize`] with its 1-based line and character column span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub kind: Tok,
    pub line: usize,
    /// 1-indexed inclusive start column in `line`.
    pub col_start: usize,
    /// 1-indexed exclusive end column in `line`.
    pub col_end: usize,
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
    let col = lexer.col_at(lexer.pos);
    out.push(Token {
        kind: Tok::Eof,
        line: lexer.line,
        col_start: col,
        col_end: col,
    });
    Ok(out)
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    line_start: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            line_start: 0,
        }
    }

    fn col_at(&self, byte_pos: usize) -> usize {
        let start = self.line_start.min(byte_pos);
        self.src[start..byte_pos].chars().count() + 1
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn skip_ws_and_comments(&mut self, out_doc: &mut Option<(String, usize, usize)>) {
        while let Some(b) = self.peek(0) {
            if b == b'\n' {
                self.line += 1;
                self.pos += 1;
                self.line_start = self.pos;
            } else if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && self.peek(1) == Some(b'/') {
                if self.peek(2) == Some(b'/') {
                    let col_start = self.col_at(self.pos);
                    self.pos += 3;
                    let text = self.read_to_eol().trim().to_string();
                    let col_end = self.col_at(self.pos);
                    *out_doc = Some((text, col_start, col_end));
                    return;
                }
                let _ = self.read_to_eol();
            } else if b == b'#' {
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
        if let Some((text, col_start, col_end)) = doc {
            return Ok(Some(Token {
                kind: Tok::Doc(text),
                line: self.line,
                col_start,
                col_end,
            }));
        }
        let Some(b) = self.peek(0) else {
            return Ok(None);
        };
        let (line, col_start) = (self.line, self.col_at(self.pos));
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
            _ => Tok::Sym(self.read_char()),
        };
        let col_end = if self.line == line {
            self.col_at(self.pos)
        } else {
            col_start + 1
        };
        Ok(Some(Token {
            kind,
            line,
            col_start,
            col_end,
        }))
    }

    fn read_string(&mut self) -> Result<String, (usize, String)> {
        let start_line = self.line;
        self.pos += 1;
        let mut out = String::new();
        while self.peek(0).is_some() {
            match self.read_char() {
                '"' => return Ok(out),
                '\\' => out.push(self.read_escape(start_line)?),
                '\n' => {
                    self.line += 1;
                    self.line_start = self.pos;
                    out.push('\n');
                }
                other => out.push(other),
            }
        }
        Err((start_line, "unterminated string literal".into()))
    }

    fn read_escape(&mut self, line: usize) -> Result<char, (usize, String)> {
        if self.peek(0).is_none() {
            return Err((line, "unterminated escape sequence".into()));
        }
        Ok(match self.read_char() {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            other => other,
        })
    }

    /// The next character, which can be several bytes: `°`.
    fn read_char(&mut self) -> char {
        let c = self.src[self.pos..].chars().next().unwrap_or(' ');
        self.pos += c.len_utf8();
        c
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
                self.line_start = self.pos;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_can_be_several_bytes() {
        let tokens = tokenize("a: ° “b” \"\\° µ\" é").unwrap();
        let kinds: Vec<_> = tokens.into_iter().map(|t| (t.kind, t.col_start)).collect();
        let expected = [
            (Tok::Ident("a".into()), 1),
            (Tok::Sym(':'), 2),
            (Tok::Sym('°'), 4),
            (Tok::Sym('“'), 6),
            (Tok::Ident("b".into()), 7),
            (Tok::Sym('”'), 8),
            (Tok::Str("° µ".into()), 10),
            (Tok::Sym('é'), 17),
            (Tok::Eof, 18),
        ];
        assert_eq!(kinds, expected);
    }

    /// What follows a text or a bracket over more lines is where it is said to be.
    #[test]
    fn places_are_counted_over_line_ends() {
        let text = "\"a\nbc\" d // e\n  [f\n g] h # i\n/// j k \n\"l\\\"m\\n\" ->";
        let tokens = tokenize(text).unwrap().into_iter();
        let places: Vec<_> = tokens
            .map(|t| (t.kind, t.line, t.col_start, t.col_end))
            .collect();
        let expected = [
            (Tok::Str("a\nbc".into()), 1, 1, 2),
            (Tok::Ident("d".into()), 2, 5, 6),
            (Tok::Bracket("f\n g".into()), 3, 3, 4),
            (Tok::Ident("h".into()), 4, 5, 6),
            (Tok::Doc("j k".into()), 5, 1, 9),
            (Tok::Str("l\"m\n".into()), 6, 1, 9),
            (Tok::Arrow, 6, 10, 12),
            (Tok::Eof, 6, 12, 12),
        ];
        assert_eq!(places, expected);
    }

    #[test]
    fn numbers_signs_and_brackets_end_where_they_should() {
        let read = |text: &str| -> String {
            let words = tokenize(text).unwrap().into_iter().map(|t| match t.kind {
                Tok::Num(n) => format!("n{n}"),
                Tok::Ident(i) => format!("i{i}"),
                Tok::Bracket(b) => format!("[{b}]"),
                Tok::Sym(c) => c.to_string(),
                Tok::Redefines => "redefines".into(),
                Tok::Subsets => "subsets".into(),
                Tok::Arrow => "arrow".into(),
                other => format!("{other:?}"),
            });
            words.collect::<Vec<_>>().join(" ")
        };
        for (text, expected) in [
            ("1_000.2_5e+1_0", "n1000.25e+1 i_0 Eof"),
            ("2E-34*3e5+4e6", "n2E-34 * n3e5 + n4e6 Eof"),
            ("1.5-2", "n1.5 - n2 Eof"),
            ("1..2", "n1 . . n2 Eof"),
            ("7.x", "n7 . ix Eof"),
            ("1:2", "n1 : n2 Eof"),
            ("[a [b] \"]\" \"[\" c]d", "[a [b] \"]\" \"[\" c] id Eof"),
            ("a::b_1::_c:d", "ia::b_1::_c : id Eof"),
            (":>>:>:-->->", "redefines subsets : - arrow arrow Eof"),
            ("a/b", "ia / ib Eof"),
        ] {
            assert_eq!(read(text), expected, "{text}");
        }
        for (text, line, problem) in [
            ("a\n\"b\nc", 2, "unterminated string literal"),
            ("a\n[b\nc", 2, "unterminated `[...]` unit bracket"),
            ("\"a\n\\", 1, "unterminated escape sequence"),
        ] {
            assert_eq!(tokenize(text), Err((line, problem.into())), "{text}");
        }
    }
}
