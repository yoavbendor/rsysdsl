//! The words of a network text: its statements, and the values that a statement holds.

use super::super::{gbps, kbps, mbps, BitsPerSecond, Seconds};

/// One statement: its words, and the statements in its `{ }`.
#[derive(Debug, PartialEq)]
pub(super) struct Statement {
    pub(super) line: usize,
    words: Vec<String>,
    pub(super) body: Option<Vec<Statement>>,
}

impl Statement {
    pub(super) fn read(&self) -> Line<'_> {
        Line {
            line: self.line,
            words: &self.words,
        }
    }

    /// The statements in `{ }`; none without them.
    pub(super) fn body(&self) -> &[Statement] {
        self.body.as_deref().unwrap_or_default()
    }

    /// An error if a statement that holds no others has a `{ }`.
    pub(super) fn no_body(&self) -> Result<(), String> {
        match self.body {
            Some(_) => Err(format!("line {}: no `{{ }}` belongs here", self.line)),
            None => Ok(()),
        }
    }
}

/// The statements of a text. One ends at the end of its line, at `;`, or with its `{ }`.
pub(super) fn statements(text: &str) -> Result<Vec<Statement>, String> {
    let mut open: Vec<(Statement, Vec<Statement>)> = Vec::new();
    let mut done = Vec::new();
    for (i, text) in text.lines().enumerate() {
        let line = i + 1;
        let mut words = Vec::new();
        for word in words_of(text, line)? {
            match word.as_str() {
                "{" => {
                    if words.is_empty() {
                        return Err(format!(
                            "line {line}: `{{` belongs on the line that it opens"
                        ));
                    }
                    let words = std::mem::take(&mut words);
                    let head = Statement {
                        line,
                        words,
                        body: None,
                    };
                    open.push((head, std::mem::take(&mut done)));
                }
                "}" => {
                    end(line, &mut words, &mut done);
                    let (mut head, before) = open
                        .pop()
                        .ok_or_else(|| format!("line {line}: `}}` closes nothing"))?;
                    head.body = Some(std::mem::replace(&mut done, before));
                    done.push(head);
                }
                ";" => end(line, &mut words, &mut done),
                _ => words.push(word),
            }
        }
        end(line, &mut words, &mut done);
    }
    match open.pop() {
        Some((head, _)) => Err(format!("line {}: this `{{` is never closed", head.line)),
        None => Ok(done),
    }
}

fn end(line: usize, words: &mut Vec<String>, done: &mut Vec<Statement>) {
    if !words.is_empty() {
        done.push(Statement {
            line,
            words: std::mem::take(words),
            body: None,
        });
    }
}

/// The words of a line without its comment. Text in quotes is one word, without the quotes.
fn words_of(text: &str, line: usize) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if rest.starts_with("//") {
            break;
        }
        let word = if matches!(first, '"' | '\'') {
            let inner = &rest[1..];
            let close = inner
                .find(first)
                .ok_or_else(|| format!("line {line}: a `{first}` is never closed"))?;
            rest = &inner[close + 1..];
            &inner[..close]
        } else {
            let single = |c: char| "{}[]:;,".contains(c);
            let ends = |(i, c): (usize, char)| {
                let next =
                    single(c) || c == '"' || c.is_whitespace() || rest[i..].starts_with("//");
                (i > 0 && (single(first) || next)).then_some(i)
            };
            let at = rest.char_indices().find_map(ends).unwrap_or(rest.len());
            let (word, after) = rest.split_at(at);
            rest = after;
            word
        };
        out.push(word.to_string());
        rest = rest.trim_start();
    }
    Ok(out)
}

/// What is still to be read of a statement.
pub(super) struct Line<'a> {
    pub(super) line: usize,
    words: &'a [String],
}

impl Line<'_> {
    /// A value as JSON in single quotes, with the fields that it has in Rust.
    pub(super) fn json<T: serde::de::DeserializeOwned>(&mut self, what: &str) -> Result<T, String> {
        let json = self.text(what)?;
        serde_json::from_str(&json).map_err(|e| self.error(format!("{what}: {e}")))
    }

    pub(super) fn error(&self, what: impl std::fmt::Display) -> String {
        format!("line {}: {what}", self.line)
    }

    /// `word` is not one of `known`.
    pub(super) fn unknown(&self, what: &str, word: &str, known: &str) -> String {
        self.error(format!("unknown {what} `{word}`; there is {known}"))
    }

    pub(super) fn word(&mut self) -> Option<&str> {
        let (first, rest) = self.words.split_first()?;
        self.words = rest;
        Some(first)
    }

    /// Whether `word` comes next; it is read then.
    pub(super) fn take(&mut self, word: &str) -> bool {
        let next = self.words.first().is_some_and(|w| w == word);
        if next {
            self.words = &self.words[1..];
        }
        next
    }

    pub(super) fn expect(&mut self, word: &str) -> Result<(), String> {
        match self.take(word) {
            true => Ok(()),
            false => Err(self.error(format!("expected `{word}`{}", self.found()))),
        }
    }

    fn found(&self) -> String {
        let next = self.words.first();
        next.map_or(" at its end".into(), |w| format!(", found `{w}`"))
    }

    /// An error if words are left.
    pub(super) fn end(&self) -> Result<(), String> {
        match self.words.first() {
            Some(word) => Err(self.error(format!("`{word}` has no meaning here"))),
            None => Ok(()),
        }
    }

    pub(super) fn text(&mut self, what: &str) -> Result<String, String> {
        match self.words.first() {
            Some(w) if !matches!(w.as_str(), "[" | "]" | ":" | ",") => {
                Ok(self.word().unwrap_or_default().into())
            }
            _ => Err(self.error(format!("expected {what}{}", self.found()))),
        }
    }

    /// The name of something: letters, digits and `_`.
    pub(super) fn name(&mut self, what: &str) -> Result<String, String> {
        let name = self.text(what)?;
        let first = name.starts_with(|c: char| c.is_alphabetic() || c == '_');
        match first && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            true => Ok(name),
            false => Err(self.error(format!("expected {what}, found `{name}`"))),
        }
    }

    /// `a, b, c`
    pub(super) fn names(&mut self, what: &str) -> Result<Vec<String>, String> {
        let mut names = vec![self.name(what)?];
        while self.take(",") {
            names.push(self.name(what)?);
        }
        Ok(names)
    }

    /// `node.port`
    pub(super) fn end_point(&mut self) -> Result<(String, String), String> {
        let text = self.text("`node.port`")?;
        match text.split_once('.') {
            Some((node, port)) if !node.is_empty() && !port.is_empty() => {
                Ok((node.into(), port.into()))
            }
            _ => Err(self.error(format!("expected `node.port`, got `{text}`"))),
        }
    }

    pub(super) fn number(&mut self, what: &str) -> Result<f64, String> {
        let text = self.text(what)?;
        let number = text.replace('_', "").parse().ok();
        number
            .filter(|n: &f64| n.is_finite())
            .ok_or_else(|| self.error(format!("invalid number `{text}` for {what}")))
    }

    /// A number above zero.
    pub(super) fn positive(&mut self, what: &str) -> Result<f64, String> {
        let n = self.number(what)?;
        match n > 0.0 {
            true => Ok(n),
            false => Err(self.error(format!("{what} must be above 0, not {n}"))),
        }
    }

    /// A number from 0 to 1.
    pub(super) fn ratio(&mut self, what: &str) -> Result<f64, String> {
        let n = self.number(what)?;
        match (0.0..=1.0).contains(&n) {
            true => Ok(n),
            false => Err(self.error(format!("{what} is from 0 to 1, not {n}"))),
        }
    }

    /// A whole number from `min` to `max`.
    pub(super) fn whole<T>(&mut self, what: &str, min: T, max: T) -> Result<T, String>
    where
        T: std::str::FromStr + PartialOrd + std::fmt::Display,
    {
        let text = self.text(what)?;
        let number = text.replace('_', "").parse::<T>().ok();
        number
            .filter(|n| *n >= min && *n <= max)
            .ok_or_else(|| self.error(format!("{what} is from {min} to {max}, not `{text}`")))
    }

    pub(super) fn vlan(&mut self) -> Result<u16, String> {
        self.whole("a VLAN", 1, 4094)
    }

    /// A time with its unit; seconds without one.
    pub(super) fn time(&mut self, what: &str) -> Result<Seconds, String> {
        let n = self.number(what)?;
        let units = [
            ("s", 1.0),
            ("ms", 1e3),
            ("us", 1e6),
            ("µs", 1e6),
            ("ns", 1e9),
        ];
        // A division, so that `20 ns` is the number that Rust reads in `20e-9`.
        Ok(Seconds(n / self.unit(&units)?.unwrap_or(1.0)))
    }

    /// A time that is not negative.
    pub(super) fn span(&mut self, what: &str) -> Result<Seconds, String> {
        let t = self.time(what)?;
        match t.0 >= 0.0 {
            true => Ok(t),
            false => Err(self.error(format!("{what} cannot be negative"))),
        }
    }

    /// A data rate with its unit; bits per second without one.
    pub(super) fn rate(&mut self, what: &str) -> Result<BitsPerSecond, String> {
        let n = self.positive(what)?;
        type Unit = fn(f64) -> BitsPerSecond;
        let units: [(&str, Unit); 7] = [
            ("bps", BitsPerSecond),
            ("Kbps", kbps),
            ("kbps", kbps),
            ("Mbps", mbps),
            ("mbps", mbps),
            ("Gbps", gbps),
            ("gbps", gbps),
        ];
        Ok(self.unit(&units)?.unwrap_or(BitsPerSecond)(n))
    }

    /// `us` or `[us]`. Another word in brackets is an error; without them it is left.
    fn unit<T: Copy>(&mut self, units: &[(&str, T)]) -> Result<Option<T>, String> {
        let bracket = self.take("[");
        let next = self.words.first();
        let unit = next.and_then(|w| units.iter().find(|(name, _)| name == w));
        if let Some((_, unit)) = unit {
            self.words = &self.words[1..];
            if bracket {
                self.expect("]")?;
            }
            return Ok(Some(*unit));
        }
        if bracket {
            let names: Vec<_> = units.iter().map(|(name, _)| *name).collect();
            let known = names.join(", ");
            return Err(self.error(format!("expected a unit ({known}){}", self.found())));
        }
        Ok(None)
    }

    /// The value that the next word stands for.
    pub(super) fn choice<T: Copy>(
        &mut self,
        what: &str,
        choices: &[(&str, T)],
    ) -> Result<T, String> {
        let word = self.text(what)?;
        let found = choices.iter().find(|(name, _)| *name == word);
        found.map(|(_, value)| *value).ok_or_else(|| {
            let names: Vec<_> = choices.iter().map(|(name, _)| *name).collect();
            self.unknown(what, &word, &names.join(", "))
        })
    }
}
