//! CLI subcommands for `.net` -> WASM and `.net` -> SysML v2 emission.
//! Full simulation (`net-sim --pcapng --feed`), checks (`net-check`), query, and view now live
//! natively in `rsysdsl` backed by `crates/sysml-net`.

use std::fs;
use std::process::ExitCode;

use asysdsl_net::{compile_net_wasm, emit_net_sysml, parse_network, NetSpec};
use serde_json::json;

use crate::{ensure_parent, flag_val, read_text};

fn load_net(file: &str) -> Result<NetSpec, String> {
    let text = read_text(file)?;
    parse_network(&text)
}

pub fn cmd_net_emit_wasm(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--out")) else {
        eprintln!(
            "usage: asysdsl net-emit-wasm <file.net|file.json> -o <out.wasm> [--layout <out.json>]"
        );
        return ExitCode::from(2);
    };
    let spec = match load_net(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let compiled = match compile_net_wasm(&spec) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = ensure_parent(&out).and_then(|()| {
        fs::write(&out, &compiled.bytes).map_err(|e| format!("failed to write '{out}': {e}"))
    }) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    if let Some(lp) = flag_val(args, "", "--layout") {
        let j = serde_json::to_string_pretty(&compiled.layout).unwrap();
        if let Err(e) = ensure_parent(&lp)
            .and_then(|()| fs::write(&lp, j).map_err(|e| format!("failed to write '{lp}': {e}")))
        {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "output": out,
            "bytes": compiled.bytes.len(),
            "exports": compiled.layout.exports,
        }))
        .unwrap()
    );
    ExitCode::SUCCESS
}

pub fn cmd_net_emit_sysml(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("usage: asysdsl net-emit-sysml <file.net|file.json> [-o <out.sysml>]");
        return ExitCode::from(2);
    };
    let spec = match load_net(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let sysml = emit_net_sysml(&spec);
    if let Some(out) = flag_val(args, "-o", "--out") {
        if let Err(e) = ensure_parent(&out).and_then(|()| {
            fs::write(&out, &sysml).map_err(|e| format!("failed to write '{out}': {e}"))
        }) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "output": out,
                "bytes": sysml.len(),
            }))
            .unwrap()
        );
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}
