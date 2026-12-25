//! `rsysdsl-examples`: the `rsysdsl` commands with the examples built in.

fn main() -> std::process::ExitCode {
    sysml_cli::run("rsysdsl-examples", showcase::models())
}
