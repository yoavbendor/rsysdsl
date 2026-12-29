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
    /// Gives `diag` its line, if the script has what it is about. What an earlier script of the
    /// session declared has none.
    pub fn locate(&self, diag: &mut MicroDiagnostic) {
        if diag.line.is_none() {
            diag.line = self.line_of(&diag.element, &diag.problem);
        }
    }

    /// The line where `pkg <name>` (including `upsert pkg` / `in pkg`) begins.
    pub fn pkg_line(&self, name: &str) -> Option<usize> {
        self.tokens
            .windows(2)
            .find_map(|w| match (&w[0].kind, &w[1].kind) {
                (Tok::Ident(kw), Tok::Ident(n)) if kw == "pkg" && n == name => Some(w[0].line),
                _ => None,
            })
    }

    fn line_of(&self, element: &str, problem: &str) -> Option<usize> {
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
        words
            .find_map(|w| self.find(span, w))
            .or_else(|| Some(self.tokens.get(span.start)?.line))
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

    /// The line in `span` where `text` stands: where it is declared, if it is a name.
    fn find(&self, span: &DefSpan, text: &str) -> Option<usize> {
        let wanted: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if !wanted.contains(|c: char| c.is_alphanumeric()) {
            return None;
        }
        let tokens = &self.tokens[span.start..span.end];
        let declared = (1..tokens.len()).find(|&i| declares(tokens, i, &wanted));
        let at =
            declared.or_else(|| (0..tokens.len()).find(|&i| starts_with(&tokens[i..], &wanted)));
        at.map(|i| tokens[i].line)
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

/// Whether `tokens`, written without spaces, start with `text`, up to the end of a token.
fn starts_with(tokens: &[Token], text: &str) -> bool {
    let mut rest = text;
    for token in tokens {
        let word: String = tok_text(&token.kind).split_whitespace().collect();
        match rest.strip_prefix(word.as_str()) {
            Some("") => return true,
            Some(more) if !word.is_empty() => rest = more,
            _ => return false,
        }
    }
    false
}

/// `R` of `satisfy(R)`, and any other text as it is.
fn in_parentheses(text: &str) -> &str {
    let inner = text
        .split_once('(')
        .map(|(_, rest)| rest.trim_end_matches(')'));
    inner.unwrap_or(text)
}
