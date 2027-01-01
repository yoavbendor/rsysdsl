//! The commands by job, for `rsysdsl --help` and `docs/COMMANDS.md`.

use clap::Command;
use std::fmt::Write;

/// Every command is in exactly one group (the test below checks it).
const JOBS: &[(&str, &[&str])] = &[
    (
        "Author: write a model",
        &[
            "new",
            "check",
            "explain",
            "tbd",
            "emit",
            "lift",
            "view",
            "paint",
            "elevate",
            "layer",
            "product-matrix",
            "note",
        ],
    ),
    (
        "Check: is it valid, complete and traced",
        &[
            "review",
            "audit",
            "lint",
            "validate",
            "trace-matrix",
            "safety-report",
            "roundtrip-check",
            "reconcile",
        ],
    ),
    (
        "Analyze: numbers and consequences",
        &[
            "budget",
            "trade-study",
            "what-if",
            "refute",
            "slice",
            "blast-radius",
            "codependence",
        ],
    ),
    (
        "Simulate: run it",
        &["verify", "run", "sim-view", "model-check"],
    ),
    #[cfg(feature = "net")]
    (
        "Network: model, run and debug an in-vehicle network",
        &[
            "net-watch",
            "net-check",
            "net-sim",
            "net-query",
            "net-view",
            "net-serve",
            "net-import",
            "net-export",
            "net-config",
            "net-wasm",
        ],
    ),
];

const START: &str = "\
Start with `new`, then `check <crate> --format markdown` after every edit. `rsysdsl <command>
--help` has the details of a command.";

fn about(tool: &Command, name: &str) -> String {
    let command = tool.find_subcommand(name);
    let about = command.and_then(Command::get_about);
    about.map(ToString::to_string).unwrap_or_default()
}

/// `tool` with the commands by job at the end of its help.
pub fn with_guide(tool: Command) -> Command {
    let mut guide = String::new();
    for (job, names) in JOBS {
        let _ = writeln!(guide, "{job}");
        for name in *names {
            let _ = writeln!(guide, "  {name:<16} {}", about(&tool, name));
        }
        guide.push('\n');
    }
    tool.after_help(guide + START)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use std::path::Path;

    const PAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/COMMANDS.md");

    #[cfg(feature = "net")]
    fn page(tool: &Command) -> String {
        let mut out = String::from(
            "# The commands by job\n\n\
             Generated from the program; `UPDATE_DOCS=1 cargo test -p sysml-cli commands` writes it \
             again.\n`rsysdsl <command> --help` lists the options.\n",
        );
        for (job, names) in JOBS {
            let _ = writeln!(
                out,
                "\n## {job}\n\n| Command | What it does |\n| --- | --- |"
            );
            for name in *names {
                let _ = writeln!(out, "| `{name}` | {} |", about(tool, name));
            }
        }
        out
    }

    #[test]
    fn every_command_has_one_job_and_a_line_in_the_docs() {
        let tool = crate::Cli::command();
        let mut known: Vec<_> = tool.get_subcommands().map(Command::get_name).collect();
        let mut listed: Vec<_> = JOBS.iter().flat_map(|(_, names)| *names).copied().collect();
        known.sort_unstable();
        listed.sort_unstable();
        assert_eq!(known, listed);
        for name in known {
            let about = about(&tool, name);
            assert!((10..=75).contains(&about.len()), "`{name}`: {about}");
        }
        #[cfg(feature = "net")]
        {
            if std::env::var_os("UPDATE_DOCS").is_some() {
                std::fs::write(PAGE, page(&tool)).unwrap();
            }
            let written = std::fs::read_to_string(PAGE).unwrap_or_default();
            assert_eq!(written, page(&tool), "run with UPDATE_DOCS=1");
        }
        #[cfg(not(feature = "net"))]
        let _ = PAGE;
    }

    /// A command that no test starts may be broken for months.
    #[test]
    fn every_command_is_started_by_a_test() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut tests = String::new();
        for file in std::fs::read_dir(dir).unwrap() {
            tests += &std::fs::read_to_string(file.unwrap().path()).unwrap_or_default();
        }
        let missing: Vec<_> = (JOBS.iter().flat_map(|(_, names)| *names))
            .filter(|name| !tests.contains(&format!("\"{name}\"")))
            .collect();
        assert!(missing.is_empty(), "no test starts {missing:?}");
    }
}
