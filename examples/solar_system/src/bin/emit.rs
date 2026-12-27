//! Writes the model as SysML (`rsysdsl check` runs it). Nothing to edit here.

fn main() -> std::process::ExitCode {
    solar_system::emit_sysml()
}
