//! Emit the AEB model: `emit [-o <out.sysml>] [--omit-std] [--std-out <std.sysml>]`.
//! Set `AEB_STAGE=1` for the shallow Stage 1 model (default: Stage 2, enriched).

fn main() -> std::process::ExitCode {
    match std::env::var("AEB_STAGE").as_deref() {
        Ok("1") => automotive_aeb::stage1::emit_sysml(),
        _ => automotive_aeb::stage2::emit_sysml(),
    }
}
