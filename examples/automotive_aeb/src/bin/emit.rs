//! Emit the AEB model: `emit [-o <out.sysml>] [--omit-std] [--std-out <std.sysml>]`.
//! Set `AEB_STAGE=1` for the shallow Stage 1 model (default: Stage 2, enriched).

fn main() -> std::process::ExitCode {
    let model = match std::env::var("AEB_STAGE").as_deref() {
        Ok("1") => automotive_aeb::build_stage1_model(),
        _ => automotive_aeb::build_stage2_model(),
    };
    sysml_emit::emit_cli::main(&model)
}
