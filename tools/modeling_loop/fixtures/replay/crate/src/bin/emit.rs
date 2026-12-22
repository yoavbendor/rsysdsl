fn main() -> std::process::ExitCode {
    sysml_emit::emit_cli::main(&kestrel_buoy::build_model())
}
