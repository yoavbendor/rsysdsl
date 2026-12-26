//! SysML names: when one must be quoted, and references written as `a.b`.

/// Escape a single SysML v2 identifier using OMG KerML restricted-name rules
/// when it is not a plain identifier or collides with a reserved keyword.
pub fn escape_sysml_name(name: &str) -> String {
    if name.starts_with('\'') && name.ends_with('\'') && name.len() >= 2 {
        return name.to_string();
    }
    if sysml_core::is_plain_name(name) {
        name.to_string()
    } else {
        let mut out = String::with_capacity(name.len() + 2);
        out.push('\'');
        for c in name.chars() {
            match c {
                '\'' => out.push_str("\\'"),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    }
}

/// The qualified name `A::b` with each name quoted where it must be.
pub fn escape_qualified(name: &str) -> String {
    let name = name.trim();
    if let Some(rest) = name.strip_prefix("$::") {
        return format!("$::{}", escape_qualified(rest));
    }
    let names = segments(name).into_iter().map(escape_sysml_name);
    names.collect::<Vec<_>>().join("::")
}

/// The feature chain `a.b` with each name quoted where it must be.
pub fn escape_path(path: &str) -> String {
    let names: Vec<String> = path.split('.').map(escape_sysml_name).collect();
    names.join(".")
}

/// The inverse of [`escape_path`]: `ecu.'first'` is `ecu.first`.
pub fn unescape_path(path: &str) -> String {
    let mut out = String::new();
    let mut chars = path.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {}
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

/// How long the quoted name is that `text` starts with, with its quotes.
pub fn quoted_len(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    chars.next().filter(|(_, c)| *c == '\'')?;
    while let Some((i, c)) = chars.next() {
        match c {
            '\'' => return Some(i + 1),
            '\\' => _ = chars.next(),
            _ => {}
        }
    }
    None
}

/// `a + b` of `(a + b)`, but nothing of `(a) + (b)`: the first `(` has to close at the end.
pub fn inside_parentheses(text: &str) -> Option<&str> {
    let inside = text.trim().strip_prefix('(')?.strip_suffix(')')?;
    let (mut open, mut rest) = (0usize, inside);
    while let Some(c) = rest.chars().next() {
        match c {
            '(' => open += 1,
            ')' => open = open.checked_sub(1)?,
            _ => {}
        }
        rest = &rest[quoted_len(rest).unwrap_or(c.len_utf8())..];
    }
    Some(inside.trim())
}

/// The names of the qualified name `A::'b::c'::d`: `::` inside quotes does not separate.
pub fn segments(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = name.trim();
    loop {
        let quoted = quoted_len(rest).unwrap_or(0);
        let Some(end) = rest[quoted..].find("::").map(|i| quoted + i) else {
            out.push(rest);
            return out;
        };
        out.push(rest[..end].trim());
        rest = rest[end + 2..].trim_start();
    }
}

/// `Tank` and `level` of `Tank::level`: the owner and the name in it.
pub fn owner_and_name(path: &str) -> Option<(&str, &str)> {
    path.rsplit_once("::")
}

/// The last name of a qualified name, a port type without its `~`: `motor` of `Car::motor`. Two
/// definitions can share it, so a lookup by it is right only in a model that went through
/// [`crate::scope::unique_names`].
pub fn last(name: &str) -> &str {
    let name = name.trim().trim_start_matches('~');
    if !name.contains('\'') {
        return name.rsplit("::").next().unwrap_or(name).trim();
    }
    segments(name).pop().unwrap_or(name)
}

/// [`last`] without quotes, for names that some models quote and others do not.
pub fn last_bare(name: &str) -> &str {
    last(name).trim_matches('\'')
}

/// What stands for `::` in a definition name that is a path: the path must be one plain name for
/// everything that reads names.
const SEPARATOR: &str = "__sub__";

/// The path `Left::Motor` as one name.
pub(crate) fn path_as_name(path: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let names = path.split("::").map(|n| n.chars().map(plain).collect());
    names.collect::<Vec<String>>().join(SEPARATOR)
}

/// The name that a definition has in SysML: without the path that
/// [`crate::scope::unique_names`] gave it.
pub fn written(name: &str) -> &str {
    name.rsplit(SEPARATOR).next().unwrap_or(name)
}

/// A name without its quotes.
pub(crate) fn bare(name: &str) -> &str {
    let name = name.trim();
    let inner = name.strip_prefix('\'').and_then(|n| n.strip_suffix('\''));
    inner.unwrap_or(name)
}

/// A qualified name without quotes.
pub(crate) fn unquoted(name: &str) -> String {
    let names: Vec<&str> = segments(name).into_iter().map(bare).collect();
    names.join("::")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parentheses_around_everything_come_off() {
        for (text, inside) in [
            ("(a + b)", Some("a + b")),
            (" ( (a) + (b) ) ", Some("(a) + (b)")),
            ("(a) + (b)", None),
            ("(a", None),
            ("a)", None),
            ("('a)' + b)", Some("'a)' + b")),
            ("('a(' + b)", Some("'a(' + b")),
            ("f(a)", None),
        ] {
            assert_eq!(inside_parentheses(text), inside, "{text}");
        }
    }

    #[test]
    fn quotes_keep_a_name_together() {
        for (name, names) in [
            ("a", vec!["a"]),
            (" A :: b ", vec!["A", "b"]),
            ("A::'b::c'::d", vec!["A", "'b::c'", "d"]),
            (r"A:: 'it\'s::b' ::d", vec!["A", r"'it\'s::b'", "d"]),
            // Not a quoted name: the quote is a letter of it.
            ("Tom's::d", vec!["Tom's", "d"]),
            ("'open::d", vec!["'open", "d"]),
        ] {
            assert_eq!(segments(name), names);
        }
        assert_eq!(quoted_len("'a b'/c"), Some(5));
        assert_eq!(quoted_len(r"'\\'c'"), Some(4));
        assert_eq!(quoted_len("a'b'"), None);
        assert_eq!(quoted_len("'"), None);
        assert_eq!(escape_qualified("'x::y'::z w"), "'x::y'::'z w'");
        assert_eq!(escape_qualified("$::a::b c"), "$::a::'b c'");
    }
}
