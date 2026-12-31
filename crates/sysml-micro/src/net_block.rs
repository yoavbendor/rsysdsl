//! A `net Name { ... }` beside the packages of a text. The packages are read here; the network is
//! `sysml_net::net::text`.

use sysml_ir::Severity;

use crate::diag::MicroDiagnostic;

/// The text without its network, and the network alone. In both, each line has the number that it
/// has in `text`.
///
/// ```
/// let (packages, net) = sysml_micro::split_net("pkg P {}\nnet N {\n  ecu a\n}");
/// assert_eq!(packages, "pkg P {}\n\n\n");
/// assert_eq!(net.unwrap(), "\nnet N {\n  ecu a\n}");
/// ```
pub fn split_net(text: &str) -> (String, Option<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut depth = 0;
    let mut at = lines.iter().map(|line| {
        let before = depth;
        depth += braces(line);
        (before, depth)
    });
    let is_net = |line: &str| line.split_whitespace().next() == Some("net");
    let begin = at
        .by_ref()
        .zip(&lines)
        .position(|((before, _), line)| before == 0 && is_net(line));
    let Some(begin) = begin else {
        return (text.to_string(), None);
    };
    // To the line of the last `}`; to the end when it is missing, which is then an error there.
    let end = match braces(lines[begin]) {
        0 => begin + 1,
        _ => at
            .position(|(_, after)| after <= 0)
            .map_or(lines.len(), |n| begin + n + 2),
    };
    let only = |keep: &dyn Fn(usize) -> bool| {
        let line = |(i, line): (usize, &&str)| if keep(i) { *line } else { "" }.to_string();
        lines
            .iter()
            .enumerate()
            .map(line)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let packages = only(&|i| i < begin || i >= end);
    let net = only(&|i| i >= begin && i < end);
    (packages, Some(net.trim_end().to_string()))
}

/// An error of the network, with the line that it begins with.
pub fn net_error(error: &str) -> MicroDiagnostic {
    let numbered = error.strip_prefix("line ").and_then(|e| e.split_once(": "));
    let line = numbered.and_then(|(n, _)| n.parse().ok());
    let problem = match (line, numbered) {
        (Some(_), Some((_, problem))) => problem,
        _ => error,
    };
    MicroDiagnostic {
        line,
        ..net_finding("syntax", Severity::Error, problem, "")
    }
}

/// What the check `check` found in the network `net`, the text of [`split_net`].
pub fn net_finding(check: &str, severity: Severity, problem: &str, net: &str) -> MicroDiagnostic {
    MicroDiagnostic {
        severity,
        line: net.lines().position(|l| !l.is_empty()).map(|i| i + 1),
        ..MicroDiagnostic::error(
            format!("net_{check}"),
            "net",
            problem,
            "change the `net Name { ... }`; see \"A network\" in docs/MSYSML.md",
        )
    }
}

/// How many more `{` than `}` the line has, outside of quotes and its comment.
fn braces(line: &str) -> i32 {
    let mut quote = None;
    let mut depth = 0;
    for (i, c) in line.char_indices() {
        // As in a network text, `'` begins a quote at the start of a word, not in `it's`.
        let after_word =
            line[..i].ends_with(|c: char| !(c.is_whitespace() || "{}[]:;,".contains(c)));
        let starts = c == '"' || c == '\'' && !after_word && line[i + 1..].contains(c);
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            _ if starts => quote = Some(c),
            '/' if line[i..].starts_with("//") => break,
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::{net_error, net_finding, split_net};
    use sysml_ir::Severity;

    #[test]
    fn a_network_between_two_packages_is_cut_out_with_its_braces() {
        let text = "pkg A { // {\n  part P { attr net = 1.0 [1] }\n}\nnet N { // }\n  ecu a [e] {\n    allow \"x:}\"\n  }\n}\npkg B {}";
        let (packages, net) = split_net(text);
        let of = |s: &str| -> Vec<usize> {
            let full = |(i, l): (usize, &str)| (!l.is_empty()).then_some(i + 1);
            s.lines().enumerate().filter_map(full).collect()
        };
        assert_eq!(of(&packages), [1, 2, 3, 9]);
        assert_eq!(of(&net.unwrap()), [4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_brace_in_single_quotes_is_text_and_an_apostrophe_is_not_a_quote() {
        let text =
            "pkg it's {\n}\nnet N {\n  switch s { x '{\"a\": \"}' y:'}' // 'z\n  }\n}\npkg B {}";
        let (packages, net) = split_net(text);
        assert_eq!(packages, "pkg it's {\n}\n\n\n\n\npkg B {}");
        assert_eq!(net.unwrap().lines().last(), Some("}"));
    }

    #[test]
    fn a_text_without_one_stays_as_it_is_and_one_without_an_end_goes_to_the_end() {
        let text = "pkg A {\n  net x\n}\n";
        assert_eq!(split_net(text), (text.to_string(), None));
        let (packages, net) = split_net("net N {\n  ecu a\npkg A {}");
        assert_eq!(packages, "\n\n");
        assert_eq!(net.unwrap(), "net N {\n  ecu a\npkg A {}");
    }

    #[test]
    fn a_network_of_one_line_ends_there_and_a_slash_is_not_a_comment() {
        for net in ["net N {}", "net N"] {
            let (packages, found) = split_net(&format!("pkg A {{ a / b }}\n{net}\npkg B {{\n}}"));
            assert_eq!(packages, "pkg A { a / b }\n\npkg B {\n}");
            assert_eq!(found.unwrap(), format!("\n{net}"));
        }
    }

    #[test]
    fn a_finding_has_the_line_and_the_words_of_the_network_reader() {
        let of = |e: &str| {
            let d = net_error(e);
            (d.code, d.severity, d.line, d.problem)
        };
        let syntax = |line, problem: &str| {
            let code = "net_syntax".to_string();
            (code, Severity::Error, line, problem.to_string())
        };
        assert_eq!(of("line 7: bad: word"), syntax(Some(7), "bad: word"));
        assert_eq!(of("line x: bad"), syntax(None, "line x: bad"));
        assert_eq!(of("no network"), syntax(None, "no network"));

        // What is found in the network as a whole is shown where it begins.
        let (_, net) = split_net("pkg A {}\n\nnet N {\n}");
        let found = net_finding("mac_clash", Severity::Warning, "two", &net.unwrap());
        let found = (found.code.as_str(), found.severity, found.line);
        assert_eq!(found, ("net_mac_clash", Severity::Warning, Some(3)));
    }
}
