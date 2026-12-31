//! Findings of the shared checks (lint, open items, the audit against the SysML library), told in
//! terms of the `.msysml` text and not of the SysML text that is generated from it.

use crate::diag::MicroDiagnostic;

/// The name that the generated text has in a finding.
pub(crate) const FILE: &str = "micro";

/// `[code] element: message`, the way that the shared checks report.
fn parts(what: &str) -> Option<(&str, &str, &str)> {
    let (code, rest) = what.strip_prefix('[')?.split_once("] ")?;
    let (element, message) = rest.split_once(": ")?;
    let is_name = !element.contains(char::is_whitespace);
    is_name.then_some((code, element, message))
}

/// Names the element of a finding, instead of the place in `generated`.
pub(crate) fn in_terms_of_the_source(d: &mut MicroDiagnostic, generated: &str) {
    let Some((code, element, message)) = parts(&d.problem) else {
        let quoted = d.problem.split('`').nth(1);
        if let Some(name) = quoted.filter(|n| !n.is_empty()) {
            d.element = name.to_string();
        }
        return;
    };
    let place = element.strip_prefix(&format!("{FILE}.sysml:"));
    let line = place.and_then(|p| p.split(':').next()?.parse::<usize>().ok());
    let Some(line) = line else {
        if element != FILE {
            d.element = element.to_string();
        }
        return;
    };
    let text = generated.lines().nth(line - 1).unwrap_or_default().trim();
    d.element = enclosing(generated, line);
    d.problem = format!("[{code}] {message}, in the SysML text `{text}`");
}

/// The path of the definition around `line`, which counts from 1.
fn enclosing(generated: &str, line: usize) -> String {
    let mut open: Vec<Option<String>> = Vec::new();
    for text in generated.lines().take(line) {
        let text = text.trim();
        if text.starts_with("doc") || text.starts_with("/*") || text.starts_with("//") {
            continue;
        }
        let mut head = text.split('{').next().and_then(name_of);
        for c in text.chars() {
            match c {
                '{' => open.push(head.take()),
                '}' => drop(open.pop()),
                _ => {}
            }
        }
    }
    open.into_iter().flatten().collect::<Vec<_>>().join("::")
}

/// `Light` of `requirement def <'R1'> Light :> Base`.
fn name_of(head: &str) -> Option<String> {
    let head = head.split(':').next().unwrap_or(head);
    let name = head.split_whitespace().last()?.trim_matches('\'');
    let is_name = name.starts_with(|c: char| c.is_alphabetic() || c == '_');
    is_name.then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "package P {\n  part def A {\n    doc /* { */\n  }\n  requirement def <'R1'> L :> B {\n    x;\n  }\n}";

    #[test]
    fn the_definition_around_a_line_is_found() {
        assert_eq!(enclosing(TEXT, 3), "P::A");
        assert_eq!(enclosing(TEXT, 6), "P::L");
        assert_eq!(enclosing(TEXT, 8), "");
        let one_line = "package P {\n  // } {\n  /* { */\n  part def A { x; }\n  part def _B {\n    require constraint { a }\n    y;";
        for (line, around) in [(3, "P"), (4, "P"), (6, "P::_B"), (7, "P::_B")] {
            assert_eq!(enclosing(one_line, line), around, "{line}");
        }
        assert_eq!(enclosing("package 'P' {\npart def _B {\n", 2), "P::_B");
    }

    #[test]
    fn a_finding_names_the_element() {
        let mut d = MicroDiagnostic::error("audit", FILE, "[x:ref] micro.sysml:6:5: bad `x`", "");
        in_terms_of_the_source(&mut d, TEXT);
        assert_eq!(d.element, "P::L");
        assert_eq!(d.problem, "[x:ref] bad `x`, in the SysML text `x;`");
        let mut d = MicroDiagnostic::warning("lint", FILE, "[no_doc] P::A: it has no text", "");
        in_terms_of_the_source(&mut d, TEXT);
        assert_eq!(d.element, "P::A");
        let mut d = MicroDiagnostic::warning("lint", FILE, "`A` has no text", "");
        in_terms_of_the_source(&mut d, TEXT);
        assert_eq!(d.element, "A");
    }
}
