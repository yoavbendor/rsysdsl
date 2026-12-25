//! The `Logic: ...` lines in the text of a requirement (`docs/LOGIC_REQUIREMENTS.md`).

use std::collections::BTreeSet;

/// Extract `Logic: ...` statements from a requirement's doc comment.
pub(crate) fn extract_logic_lines(doc: Option<&str>) -> Vec<String> {
    let Some(doc) = doc else {
        return Vec::new();
    };
    doc.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .split_once("Logic:")
                .map(|(_, rest)| rest.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .collect()
}

/// Extract `(predicates, constants)` from `Logic: ...` lines following `docs/LOGIC_REQUIREMENTS.md`
/// syntax (`pred(arg1, arg2)` with `&&`, `=>`, `!=`, ignoring `false`, uppercase variables, and `_`).
pub(crate) fn extract_logic_symbols(lines: &[String]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut predicates = BTreeSet::new();
    let mut constants = BTreeSet::new();

    #[derive(PartialEq, Eq)]
    enum Tok {
        Ident(String),
        LParen,
        RParen,
        Other,
    }

    for line in lines {
        let mut toks = Vec::new();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i] as char;
            if c.is_whitespace() {
                i += 1;
            } else if c.is_ascii_alphanumeric() || c == '_' {
                let start = i;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                toks.push(Tok::Ident(line[start..i].to_string()));
            } else if c == '(' {
                toks.push(Tok::LParen);
                i += 1;
            } else if c == ')' {
                toks.push(Tok::RParen);
                i += 1;
            } else {
                toks.push(Tok::Other);
                i += 1;
            }
        }

        let mut paren_depth = 0usize;
        for idx in 0..toks.len() {
            match &toks[idx] {
                Tok::LParen => paren_depth += 1,
                Tok::RParen => paren_depth = paren_depth.saturating_sub(1),
                Tok::Ident(ident) => {
                    let is_lowercase_ident =
                        ident != "false" && ident.starts_with(|c: char| c.is_ascii_lowercase());
                    if !is_lowercase_ident {
                        continue;
                    }
                    let next_is_lparen = matches!(toks.get(idx + 1), Some(Tok::LParen));
                    if next_is_lparen {
                        predicates.insert(ident.clone());
                    } else if paren_depth > 0 {
                        constants.insert(ident.clone());
                    }
                }
                Tok::Other => {}
            }
        }
    }

    (predicates, constants)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logic_helpers_extract_predicates_and_constants() {
        let lines = extract_logic_lines(Some(
            "Thermal policy.\nLogic: power_flow(ac_adapter, bus) && before(X, Y)\nLogic: optics(window, opaque) => false\n",
        ));
        assert_eq!(
            lines,
            vec![
                "power_flow(ac_adapter, bus) && before(X, Y)".to_string(),
                "optics(window, opaque) => false".to_string(),
            ]
        );
        let (preds, terms) = extract_logic_symbols(&lines);
        assert_eq!(
            preds,
            BTreeSet::from(["before".into(), "optics".into(), "power_flow".into()])
        );
        assert_eq!(
            terms,
            BTreeSet::from([
                "ac_adapter".into(),
                "bus".into(),
                "opaque".into(),
                "window".into()
            ])
        );
    }
}
