//! `rsysdsl` for models in files and in crates of their own. It has no model built in.

fn main() -> std::process::ExitCode {
    sysml_cli::run("rsysdsl", Vec::new())
}
