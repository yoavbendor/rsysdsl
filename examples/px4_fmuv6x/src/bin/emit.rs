//! Emit the PX4 model: `emit [-o <out.sysml>] [--omit-std] [--std-out <std.sysml>]`.
//! Set `PX4_CYCLE=1` for the shallow Cycle 1 hardware spine (default: Cycle 4, full brownfield).

fn main() -> std::process::ExitCode {
    let model = match std::env::var("PX4_CYCLE").as_deref() {
        Ok("1") => px4_fmuv6x::build_cycle1_model(),
        _ => px4_fmuv6x::build_cycle4_model(),
    };
    sysml_emit::emit_cli::main(&model)
}
