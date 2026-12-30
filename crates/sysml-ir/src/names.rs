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

/// The feature chain `a.b` with each name quoted where it must be. A name with a `.` in it already
/// has its quotes: `'3.3 V'.out`.
pub fn escape_path(path: &str) -> String {
    let names: Vec<String> = split(path, ".").into_iter().map(escape_qualified).collect();
    names.join(".")
}

/// The names of the feature chain `'3.3 V'.out`, without their quotes.
pub fn path_names(path: &str) -> Vec<&str> {
    split(path, ".").into_iter().map(bare).collect()
}

/// The first of [`path_names`]: the feature that the path starts from.
pub fn path_root(path: &str) -> &str {
    bare(split(path, ".")[0])
}

/// `name` for a path: in quotes if it has a sign in it that divides paths.
pub fn as_path_name(name: &str) -> String {
    match name.contains('.') || name.contains("::") {
        true => escape_sysml_name(name),
        false => name.to_string(),
    }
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
    split(name, "::")
}

/// What stands between the `signs` that are not in quotes.
fn split<'a>(text: &'a str, sign: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let (mut start, mut at) = (0, 0);
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        // A quote inside a name is a letter of it.
        let quoted = quoted_len(rest).filter(|_| is_name_start(&text[..at]));
        if rest.starts_with(sign) {
            out.push(text[start..at].trim());
            at += sign.len();
            start = at;
        } else {
            at += quoted.unwrap_or(c.len_utf8());
        }
    }
    out.push(text[start..].trim());
    out
}

/// Whether a name can start after `before`.
fn is_name_start(before: &str) -> bool {
    let last = before.trim_end().chars().last();
    last.is_none_or(|c| c == ':' || c == '.')
}

/// `Tank` and `level` of `Tank::level`: the owner and the name in it.
pub fn owner_and_name(path: &str) -> Option<(&str, &str)> {
    let name = segments(path).pop()?;
    let owner = path.trim_end().strip_suffix(name)?.trim_end();
    Some((owner.strip_suffix("::")?, name))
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
    bare(last(name))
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
pub fn bare(name: &str) -> &str {
    let name = name.trim();
    match quoted_len(name) == Some(name.len()) {
        true => &name[1..name.len() - 1],
        false => name,
    }
}

/// A qualified name without quotes.
pub(crate) fn unquoted(name: &str) -> String {
    let names: Vec<&str> = segments(name).into_iter().map(bare).collect();
    names.join("::")
}

/// The name of `known` that `name` most likely is a misspelling of: at most a third of its letters differ.
pub fn closest<'n>(name: &str, known: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    let most = (name.chars().count() / 3).clamp(1, 3);
    let near = known.into_iter().map(|k| (edits(name, k), k));
    let near = near.filter(|(n, _)| (1..=most).contains(n));
    near.min().map(|(_, known)| known)
}

/// How many letters to add, remove or change to make `b` of `a`.
fn edits(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.chars().count()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.chars().enumerate() {
            let changed = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = changed.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[row.len() - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misspelled_name_is_recognized() {
        let known = ["PowerPort", "Fan", "FanMode"];
        for (name, meant) in [
            ("FanMod", Some("FanMode")),
            ("FanModex", Some("FanMode")),
            ("PowrPort", Some("PowerPort")),
            ("PowerProt", Some("PowerPort")),
            ("Fun", Some("Fan")),
            ("Fan", None),
            ("Pump", None),
            ("", None),
        ] {
            assert_eq!(closest(name, known), meant, "{name}");
        }
        for (a, b, n) in [
            ("", "abc", 3),
            ("abc", "", 3),
            ("abc", "ac", 1),
            ("ab", "ba", 2),
        ] {
            assert_eq!(edits(a, b), n, "{a} {b}");
        }
    }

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

    #[test]
    fn a_name_is_quoted_where_it_must_be() {
        for (name, written) in [
            ("a", "a"),
            ("end", "'end'"),
            ("3.3 V", "'3.3 V'"),
            ("'a b'", "'a b'"),
            ("'", r"'\''"),
            ("'open", r"'\'open'"),
            ("it's\n\r\t\\", r"'it\'s\n\r\t\\'"),
        ] {
            assert_eq!(escape_sysml_name(name), written);
        }
        assert_eq!(unescape_path(r"ecu.'it\'s\n\r\t\\'"), "ecu.it's\n\r\t\\");
    }

    /// A `.` divides a path, but not in quotes: many parts have a name such as `3.3 V`.
    #[test]
    fn a_path_is_its_names() {
        for (path, names, written) in [
            ("a", vec!["a"], "a"),
            (" a . b ", vec!["a", "b"], "a.b"),
            ("ecu.my port", vec!["ecu", "my port"], "ecu.'my port'"),
            ("'3.3 V'.x", vec!["3.3 V", "x"], "'3.3 V'.x"),
            ("a.'3.3 V'", vec!["a", "3.3 V"], "a.'3.3 V'"),
            ("L::'b.c'.d", vec!["L::'b.c'", "d"], "L::'b.c'.d"),
            ("Tom's.Ann's", vec!["Tom's", "Ann's"], r"'Tom\'s'.'Ann\'s'"),
        ] {
            assert_eq!(path_names(path), names);
            assert_eq!(path_root(path), names[0]);
            assert_eq!(escape_path(path), written);
        }
        assert_eq!(as_path_name("3.3 V"), "'3.3 V'");
        assert_eq!(as_path_name("a::b"), "'a::b'");
        assert_eq!(as_path_name("my port"), "my port");
    }

    #[test]
    fn the_last_name_is_in_the_others() {
        for (path, owner, name, without_quotes) in [
            ("A::b", Some("A"), "b", "b"),
            ("A::B::~c", Some("A::B"), "~c", "~c"),
            ("A::'b::c'", Some("A"), "'b::c'", "b::c"),
            ("'a b'::'c d'", Some("'a b'"), "'c d'", "c d"),
            ("b", None, "b", "b"),
        ] {
            assert_eq!(owner_and_name(path), owner.map(|o| (o, name)));
            assert_eq!((last(path), last_bare(path)), (name, without_quotes));
        }
        assert_eq!(last("~A::P"), "P");
        assert_eq!(unquoted("'a b'::c"), "a b::c");
        assert_eq!(path_as_name("Left::Motor 2"), "Left__sub__Motor_2");
        assert_eq!(written("Left__sub__Motor_2"), "Motor_2");
    }
}
