//! Where each definition stands in the `.msysml` text, and the line that a diagnostic is about.

use crate::diag::MicroDiagnostic;
use crate::lexer::{Tok, Token};
use crate::parse_util::tok_text;

/// One definition: its path and its tokens.
#[derive(Debug, Clone)]
pub(crate) struct DefSpan {
    pub path: String,
    pub start: usize,
    pub end: usize,
}

/// The tokens of a script and the definitions in it.
#[derive(Debug, Clone, Default)]
pub(crate) struct SourceMap {
    pub tokens: Vec<Token>,
    pub defs: Vec<DefSpan>,
}

/// Words after which a name is declared, not used.
const DECLARES: [&str; 10] = [
    "attr", "part", "port", "mode", "let", "item", "in", "out", "end", "import",
];

impl SourceMap {
    /// Gives `diag` its line and character column span, if the script has what it is about.
    pub fn locate(&self, diag: &mut MicroDiagnostic) {
        if diag.line.is_none() {
            if let Some((line, cs, ce)) = self.span_of(&diag.element, &diag.problem) {
                diag.line = Some(line);
                diag.col_start = Some(cs);
                diag.col_end = Some(ce);
            }
        }
    }

    /// The `(line, col_start, col_end)` span where `pkg <name>` begins.
    pub fn pkg_span(&self, name: &str) -> Option<(usize, usize, usize)> {
        self.tokens
            .windows(2)
            .find_map(|w| match (&w[0].kind, &w[1].kind) {
                (Tok::Ident(kw), Tok::Ident(n)) if kw == "pkg" && n == name => {
                    let end = if w[1].line == w[0].line {
                        w[1].col_end
                    } else {
                        w[0].col_end
                    };
                    Some((w[0].line, w[0].col_start, end))
                }
                _ => None,
            })
    }

    fn span_of(&self, element: &str, problem: &str) -> Option<(usize, usize, usize)> {
        let path: Vec<&str> = element
            .split("::")
            .flat_map(|seg| seg.split('.'))
            .filter(|seg| !seg.is_empty())
            .collect();
        let (span, used) = (1..=path.len())
            .rev()
            .find_map(|n| Some((self.definition(&path[..n].join("::"))?, n)))?;
        let own_name = sysml_ir::names::last(&span.path);
        let inner = path[used..].iter().map(|s| in_parentheses(s));
        let mut quoted: Vec<_> = problem.split('`').skip(1).step_by(2).collect();
        // A whole formula tells more than a name in it.
        quoted.sort_by_key(|text| std::cmp::Reverse(text.len()));
        let mut words = inner.chain(quoted).filter(|w| *w != own_name);
        words.find_map(|w| self.find(span, w)).or_else(|| {
            let t = self.tokens.get(span.start)?;
            Some((t.line, t.col_start, t.col_end))
        })
    }

    /// The line of the second declaration of `name` in the definition `path` of `line`.
    pub fn second_declaration(&self, path: &str, line: usize, name: &str) -> Option<usize> {
        let starts = |d: &&DefSpan| self.tokens[d.start].line == line;
        let span = self.defs.iter().filter(|d| d.path == path).find(starts)?;
        let tokens = &self.tokens[span.start..span.end];
        let is_name = |i: &usize| matches!(&tokens[*i].kind, Tok::Ident(n) if n == name);
        let mut declared = (1..tokens.len()).filter(|i| declares(tokens, *i, name));
        let second = declared
            .nth(1)
            .or_else(|| (0..tokens.len()).filter(is_name).nth(1));
        second.map(|i| tokens[i].line).or(Some(line))
    }

    /// The last definition with this path, or with one that ends with it.
    fn definition(&self, path: &str) -> Option<&DefSpan> {
        let tail = format!("::{path}");
        let is_it = |d: &&DefSpan| d.path == path || d.path.ends_with(&tail);
        self.defs.iter().rev().find(is_it)
    }

    /// The `(line, col_start, col_end)` in `span` where `text` stands: declaration first.
    fn find(&self, span: &DefSpan, text: &str) -> Option<(usize, usize, usize)> {
        let wanted: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if !wanted.contains(|c: char| c.is_alphanumeric()) {
            return None;
        }
        let tokens = &self.tokens[span.start..span.end];
        if let Some(i) = (1..tokens.len()).find(|&i| declares(tokens, i, &wanted)) {
            let t = &tokens[i];
            return Some((t.line, t.col_start, t.col_end));
        }
        (0..tokens.len()).find_map(|i| {
            let end_idx = match_end(&tokens[i..], &wanted)?;
            let first = &tokens[i];
            let last = &tokens[i + end_idx];
            let col_end = if last.line == first.line {
                last.col_end
            } else {
                first.col_end
            };
            Some((first.line, first.col_start, col_end))
        })
    }
}

fn declares(tokens: &[Token], at: usize, name: &str) -> bool {
    let after = match &tokens[at - 1].kind {
        Tok::Ident(word) => DECLARES.contains(&word.as_str()),
        Tok::Redefines => true,
        _ => false,
    };
    after && matches!(&tokens[at].kind, Tok::Ident(n) if n == name)
}

/// If `tokens`, written without spaces, start with `text`, return the index of the last matched token.
fn match_end(tokens: &[Token], text: &str) -> Option<usize> {
    let mut rest = text;
    for (idx, token) in tokens.iter().enumerate() {
        let word: String = tok_text(&token.kind).split_whitespace().collect();
        match rest.strip_prefix(word.as_str()) {
            Some("") => return Some(idx),
            Some(more) if !word.is_empty() => rest = more,
            _ => return None,
        }
    }
    None
}

/// `R` of `satisfy(R)`, and any other text as it is.
fn in_parentheses(text: &str) -> &str {
    let inner = text
        .split_once('(')
        .map(|(_, rest)| rest.trim_end_matches(')'));
    inner.unwrap_or(text)
}
