//! Lightweight source-span side-table mapping `.msysml` `pkg` and `net` declarations back to
//! their exact `(line, end_line, col_start, col_end)` positions for interactive playground linking.

use serde::Serialize;

/// One navigable declaration in a `.msysml` document (1-based lines and UTF-16/char columns).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SymbolSpan {
    pub kind: String,
    pub name: String,
    pub key: String,
    pub line: usize,
    pub end_line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

const PKG_KEYWORDS: &[&str] = &[
    "part",
    "module",
    "core",
    "feature",
    "product",
    "port",
    "interface",
    "item",
    "action",
    "calc",
    "state",
    "mode",
    "req",
    "enum",
    "analysis",
    "variation",
    "verify",
    "allocate",
    "alloc",
];

const NET_KEYWORDS: &[&str] = &[
    "sensor",
    "ecu",
    "mcu",
    "actuator",
    "station",
    "bridge",
    "switch",
    "link",
    "stream",
    "req",
    "sync_domain",
    "mipi",
    "pipeline",
    "service",
];

/// Extract declaration spans from a combined `.msysml` source (including any `net { ... }` block).
pub fn extract_symbols(src: &str) -> Vec<SymbolSpan> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut scope: Vec<(usize, String)> = Vec::new(); // (brace_depth, scope_name)
    let mut depth = 0usize;
    let mut in_net = false;
    let mut net_depth = 0usize;

    for (idx, raw) in lines.iter().enumerate() {
        let code = raw.split("//").next().unwrap_or("");
        let trimmed = code.trim();
        let ln = idx + 1;
        if trimmed.is_empty() {
            continue;
        }

        let tokens: Vec<&str> = trimmed
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(c, '{' | '}' | ':' | ';' | ',' | '(' | ')' | '[' | ']')
            })
            .filter(|t| !t.is_empty())
            .collect();

        if let Some(&first_tok) = tokens.first() {
            let (kw, name_idx) = if !in_net && first_tok == "abstract" {
                match tokens.get(1).copied() {
                    Some(next_kw) => (next_kw, 2),
                    None => (first_tok, 1),
                }
            } else {
                (first_tok, 1)
            };
            if !in_net && kw == "pkg" {
                if let Some(name) = clean_ident(tokens.get(name_idx).copied()) {
                    let end_line = find_block_end(&lines, idx);
                    let (cs, ce) = ident_col(raw, name);
                    out.push(SymbolSpan {
                        kind: "pkg".into(),
                        name: name.into(),
                        key: name.into(),
                        line: ln,
                        end_line,
                        col_start: cs,
                        col_end: ce,
                    });
                    if code.contains('{') {
                        scope.push((depth + 1, name.into()));
                    }
                }
            } else if !in_net && kw == "net" && code.contains('{') {
                if let Some(name) = clean_ident(tokens.get(name_idx).copied()) {
                    let end_line = find_block_end(&lines, idx);
                    let (cs, ce) = ident_col(raw, name);
                    out.push(SymbolSpan {
                        kind: "net".into(),
                        name: name.into(),
                        key: name.into(),
                        line: ln,
                        end_line,
                        col_start: cs,
                        col_end: ce,
                    });
                    in_net = true;
                    net_depth = depth + 1;
                    scope.push((depth + 1, name.into()));
                }
            } else if in_net && depth == net_depth && NET_KEYWORDS.contains(&kw) {
                if let Some(name) = clean_ident(tokens.get(name_idx).copied()) {
                    let end_line = if code.contains('{') {
                        find_block_end(&lines, idx)
                    } else {
                        ln
                    };
                    let (cs, ce) = ident_col(raw, name);
                    let key = make_key(&scope, name);
                    let norm_kind = if kw == "switch" { "bridge" } else { kw };
                    out.push(SymbolSpan {
                        kind: norm_kind.into(),
                        name: name.into(),
                        key,
                        line: ln,
                        end_line,
                        col_start: cs,
                        col_end: ce,
                    });
                }
            } else if !in_net && PKG_KEYWORDS.contains(&kw) {
                if let Some(name) = clean_ident(tokens.get(name_idx).copied()) {
                    let end_line = if code.contains('{') {
                        find_block_end(&lines, idx)
                    } else {
                        ln
                    };
                    let (cs, ce) = ident_col(raw, name);
                    let key = make_key(&scope, name);
                    out.push(SymbolSpan {
                        kind: kw.into(),
                        name: name.into(),
                        key,
                        line: ln,
                        end_line,
                        col_start: cs,
                        col_end: ce,
                    });
                    if code.contains('{')
                        && matches!(
                            kw,
                            "part" | "module" | "core" | "feature" | "product" | "state"
                        )
                    {
                        scope.push((depth + 1, name.into()));
                    }
                }
            }
        }

        depth = depth.saturating_add_signed(brace_delta(code));
        while let Some((d, _)) = scope.last() {
            if depth < *d {
                scope.pop();
            } else {
                break;
            }
        }
        if in_net && depth < net_depth {
            in_net = false;
        }
    }

    out
}

fn clean_ident(tok: Option<&str>) -> Option<&str> {
    let t = tok?.trim_matches('"');
    let first = t.chars().next()?;
    (first.is_ascii_alphabetic() || first == '_').then_some(t)
}

fn make_key(scope: &[(usize, String)], name: &str) -> String {
    if scope.is_empty() {
        return name.to_string();
    }
    let mut parts: Vec<&str> = scope.iter().map(|(_, s)| s.as_str()).collect();
    parts.push(name);
    parts.join("::")
}

fn ident_col(raw: &str, name: &str) -> (usize, usize) {
    let code = raw.split("//").next().unwrap_or("");
    let mut search_from = 0usize;
    while let Some(rel) = code[search_from..].find(name) {
        let pos = search_from + rel;
        let before_ok = pos == 0
            || !code[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after = &code[pos + name.len()..];
        let after_ok = after
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        // Prefer the identifier after the leading keyword when name matches a prefix of the keyword.
        if before_ok && after_ok && pos > code.len() - code.trim_start().len() {
            let cs = code[..pos].chars().count() + 1;
            return (cs, cs + name.chars().count());
        }
        search_from = pos + name.len().max(1);
    }
    let lead = raw.chars().take_while(|c| c.is_whitespace()).count() + 1;
    (lead, lead + name.chars().count().max(1))
}

fn find_block_end(lines: &[&str], start: usize) -> usize {
    let mut d = 0isize;
    let mut saw_open = false;
    for (offset, raw) in lines[start..].iter().enumerate() {
        let code = raw.split("//").next().unwrap_or("");
        if code.contains('{') {
            saw_open = true;
        }
        d += brace_delta(code);
        if saw_open && d <= 0 {
            return start + offset + 1;
        }
    }
    start + 1
}

fn brace_delta(code: &str) -> isize {
    let mut delta = 0isize;
    let mut in_str = false;
    for ch in code.chars() {
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            if ch == '{' {
                delta += 1;
            } else if ch == '}' {
                delta -= 1;
            }
        }
    }
    delta
}
