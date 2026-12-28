//! CLI subcommands for `asysdsl-net` (`net-check`, `net-sim`, `net-query`, `net-emit-wasm`,
//! `net-emit-sysml`, `net-view`).

use std::fs;
use std::process::ExitCode;

use asysdsl_net::{
    check_all, compile_net_wasm, emit_net_sysml, parse_network, render_net_html, simulate, NetSpec,
    Observer,
};
use serde_json::json;

use crate::{ensure_parent, flag_val, read_text};

fn load_net(file: &str) -> Result<NetSpec, String> {
    let text = read_text(file)?;
    parse_network(&text)
}

fn parse_time_arg(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    let (num, scale) = if let Some(v) = s.strip_suffix("[ms]").or_else(|| s.strip_suffix("ms")) {
        (v.trim(), 1e6)
    } else if let Some(v) = s
        .strip_suffix("[us]")
        .or_else(|| s.strip_suffix("us"))
        .or_else(|| s.strip_suffix("µs"))
    {
        (v.trim(), 1e3)
    } else if let Some(v) = s.strip_suffix("[ns]").or_else(|| s.strip_suffix("ns")) {
        (v.trim(), 1.0)
    } else if let Some(v) = s.strip_suffix("[s]").or_else(|| s.strip_suffix('s')) {
        (v.trim(), 1e9)
    } else {
        (s, 1e9)
    };
    num.parse::<f64>()
        .map(|v| (v.max(0.0) * scale).round() as u64)
        .map_err(|_| format!("invalid time `{raw}`"))
}

pub fn cmd_net_check(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("usage: asysdsl net-check <file.net|file.json>");
        return ExitCode::from(2);
    };
    let spec = match load_net(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let (findings, burst) = check_all(&spec);
    let errors = findings.iter().filter(|f| f.is_error()).count();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": errors == 0,
            "error_count": errors,
            "findings": findings,
            "queues": burst.queues,
        }))
        .unwrap()
    );
    if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

pub fn cmd_net_sim(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!(
            "usage: asysdsl net-sim <file.net|file.json> [--out <run.jsonl>] [--pcapng <out.pcapng>] [--capture <glob>]"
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
    if let Some(pcap_path) = flag_val(args, "-p", "--pcapng") {
        let cap_glob = flag_val(args, "-c", "--capture");
        let bytes = asysdsl_net::write_pcapng_bytes(&spec, cap_glob.as_deref());
        if let Err(e) = ensure_parent(&pcap_path).and_then(|()| {
            fs::write(&pcap_path, bytes).map_err(|e| format!("failed to write '{pcap_path}': {e}"))
        }) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    let (summary, obs) = match simulate(spec) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Some(out) = flag_val(args, "-o", "--out") {
        let jsonl = obs.to_jsonl();
        if let Err(e) = ensure_parent(&out).and_then(|()| {
            fs::write(&out, jsonl).map_err(|e| format!("failed to write '{out}': {e}"))
        }) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    if summary.status == sysml_ir::Verdict::Pass {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

pub fn cmd_net_query(args: &[String]) -> ExitCode {
    if args.len() < 2 {
        eprintln!("usage: asysdsl net-query <run.jsonl> <glob> [--at <time>]");
        return ExitCode::from(2);
    }
    let text = match read_text(&args[0]) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let obs = match Observer::from_jsonl(&text) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let at_ns = match flag_val(args, "", "--at") {
        Some(raw) => match parse_time_arg(&raw) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        },
        None => u64::MAX,
    };
    let rows: Vec<_> = obs
        .query(&args[1], at_ns)
        .into_iter()
        .map(|(path, value, t_ns)| json!({ "path": path, "value": value, "t_ns": t_ns }))
        .collect();
    println!("{}", serde_json::to_string_pretty(&rows).unwrap());
    ExitCode::SUCCESS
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
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}

pub fn cmd_net_view(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--out")) else {
        eprintln!("usage: asysdsl net-view <file.net|file.json> -o <out.html>");
        return ExitCode::from(2);
    };
    let spec = match load_net(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let (findings, _) = check_all(&spec);
    let (summary, obs) = match simulate(spec.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let html = render_net_html(&spec, &summary, &obs, &findings);
    if let Err(e) = ensure_parent(&out)
        .and_then(|()| fs::write(&out, &html).map_err(|e| format!("failed to write '{out}': {e}")))
    {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "ok": true, "output": out, "bytes": html.len() }))
            .unwrap()
    );
    ExitCode::SUCCESS
}
