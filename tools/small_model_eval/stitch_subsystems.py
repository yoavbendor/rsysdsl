#!/usr/bin/env python3
"""Multi-subsystem JSON-Spec stitcher for large multi-subsystem rsysdsl models.

Allows a small model (2B-14B) to generate one compact 15-template JSON spec per
subsystem (staying inside the ~250-400 token sweet spot where small models get
Turn-1 PASS) and then deterministically stitches all subsystems into a single
multi-package `rsysdsl` crate with shared inter-subsystem interfaces, top-level
mission requirements, and a unified `MissionContext` IBD.

Usage:
  # 1. Deterministic stitch from a manifest containing subsystem specs:
  python3 tools/small_model_eval/stitch_subsystems.py \
      --manifest mission_manifest.json --dir ~/my_sys/big_system --check

  # 2. End-to-end LLM generation per subsystem + stitch + rsysdsl check:
  python3 tools/small_model_eval/stitch_subsystems.py \
      --manifest mission_prompts.json --provider ollama --model gemma4:e2b \
      --dir ~/my_sys/big_system --check

Zero third-party Python dependencies (stdlib only).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import spec_to_rsysdsl as s2r  # noqa: E402


def stitch_manifest_to_rust(manifest: dict) -> tuple[str, list[str]]:
    """Deterministically stitch a multi-subsystem manifest into a multi-package rsysdsl crate."""
    errors: list[str] = []
    sys_name = manifest.get("system_name") or "mission_system"
    sys_pascal = s2r.to_pascal(sys_name)
    sys_snake = s2r.to_snake(sys_name)

    subsystems = manifest.get("subsystems") or []
    if len(subsystems) < 2:
        return "", ["manifest must contain at least 2 subsystems"]

    # 1. Normalize shared inter-subsystem signals
    shared_sigs: dict[str, dict] = {}
    for s in manifest.get("shared_signals") or []:
        base = s2r.to_pascal(s["name"])
        for suffix in ("Port", "Link", "Signal", "Item"):
            if base.endswith(suffix) and len(base) > len(suffix):
                base = base[: -len(suffix)]
        shared_sigs[base] = {
            "base": base,
            "snake": s2r.to_snake(base),
            "unit": s.get("unit", "dimensionless"),
            "default_value": s.get("default_value"),
        }

    def resolve_shared_sig(raw: str) -> str | None:
        p = s2r.to_pascal(raw)
        if p in shared_sigs:
            return p
        for suffix in ("Port", "Link", "Signal", "Item"):
            if p.endswith(suffix) and p[: -len(suffix)] in shared_sigs:
                return p[: -len(suffix)]
        return None

    # 2. Index subsystems and collect boundary ports from inter_connections
    sub_by_snake: dict[str, dict] = {}
    sub_order: list[str] = []
    for sub in subsystems:
        sname = s2r.to_snake(sub["name"])
        if sname in sub_by_snake:
            errors.append(f"duplicate subsystem name `{sname}`")
            continue
        if not isinstance(sub.get("spec"), dict):
            errors.append(f"subsystem `{sname}` is missing compiled `spec` dict")
            continue
        sub_by_snake[sname] = {
            "snake": sname,
            "pascal": s2r.to_pascal(sub["name"]),
            "spec": sub["spec"],
            "out_ports": [],
            "in_ports": [],
            "extra_satisfies": [],
        }
        sub_order.append(sname)

    resolved_inter: list[dict] = []
    for ic in manifest.get("inter_connections") or []:
        fp = s2r.to_snake(ic["from_subsystem"])
        tp = s2r.to_snake(ic["to_subsystem"])
        sig = resolve_shared_sig(ic["signal"])
        if fp not in sub_by_snake:
            errors.append(f"inter_connection `{ic['name']}` unknown from_subsystem `{ic['from_subsystem']}`")
            continue
        if tp not in sub_by_snake:
            errors.append(f"inter_connection `{ic['name']}` unknown to_subsystem `{ic['to_subsystem']}`")
            continue
        if fp == tp:
            errors.append(f"inter_connection `{ic['name']}` connects subsystem `{fp}` to itself")
            continue
        if not sig:
            errors.append(f"inter_connection `{ic['name']}` unknown shared signal `{ic['signal']}`")
            continue
        sig_entry = (sig, shared_sigs[sig]["snake"])
        if sig_entry not in sub_by_snake[fp]["out_ports"]:
            sub_by_snake[fp]["out_ports"].append(sig_entry)
        if sig_entry not in sub_by_snake[tp]["in_ports"]:
            sub_by_snake[tp]["in_ports"].append(sig_entry)
        resolved_inter.append(
            {
                "name": s2r.to_camel(ic["name"]),
                "signal": sig,
                "from": fp,
                "to": tp,
                "tbd_reason": ic.get("tbd_reason"),
            }
        )

    # 3. Top-level mission requirements (satisfied by target subsystem context)
    mission_req_lines: list[str] = []
    for r in manifest.get("top_requirements") or []:
        rid = r["id"].strip()
        rname = s2r.to_pascal(r["name"])
        if not rname.endswith("Req"):
            rname += "Req"
        metric = s2r.to_snake(r["metric"])
        op = r["op"] if r["op"] in ("<=", ">=") else "<="
        unit = r.get("unit") or "dimensionless"
        lim = r.get("limit_value")
        tbd = r.get("tbd_reason")
        target_sub = s2r.to_snake(r.get("satisfied_by_subsystem") or sub_order[0])
        if target_sub not in sub_by_snake:
            errors.append(f"top_requirement `{rid}` targets unknown subsystem `{target_sub}`")
            continue
        sub_by_snake[target_sub]["extra_satisfies"].append((rname, rid))

        lim_attr = s2r.emit_attr_line(
            {
                "name": f"limit_{metric}",
                "unit": unit,
                "value": lim,
                "tbd_reason": tbd or (f"{metric} limit TBD" if lim is None else None),
            },
            indent="        ",
        )
        ev_parts = ["dimensionless" if unit == "dimensionless" else f'unit = "{unit}"', "evidence"]
        ev_ty = "f64" if unit == "dimensionless" else "Quantity<f64>"
        ev_attr = f"        #[sysml::attr({', '.join(ev_parts)})]\n        pub actual_{metric}: {ev_ty},"
        mission_req_lines.append(
            f"""    /// Source: {s2r.escape_str(r['source'])}
    #[sysml::requirement(id = "{s2r.escape_str(rid)}")]
    #[sysml::rationale("Source: {s2r.escape_str(r['source'])}")]
    #[sysml::require_constraint(actual_{metric} {op} limit_{metric})]
    #[derive(Debug, Clone, Copy)]
    pub struct {rname} {{
{lim_attr}
{ev_attr}
    }}"""
        )

    if errors:
        return "", errors

    # 4. Emit SharedTypes package
    shared_types_lines: list[str] = []
    use_shared_base = bool(shared_sigs)
    if use_shared_base:
        shared_types_lines.append(
            f"    #[sysml::interface(abstract)]\n    #[derive(Debug, Clone, Copy, Default)]\n    pub struct {sys_pascal}SharedChannel {{}}"
        )
    for sig in shared_sigs.values():
        b = sig["base"]
        u = sig["unit"]
        dv = sig["default_value"]
        val_field = s2r.emit_attr_line(
            {"name": "value", "unit": u, "value": 0.0 if dv is None else dv},
            indent="        ",
        )
        spec_line = f"\n    #[sysml::specializes({sys_pascal}SharedChannel)]" if use_shared_base else ""
        shared_types_lines.append(
            f"""    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct {sys_pascal}{b}Item {{
{val_field}
    }}

    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct {sys_pascal}{b}Port {{
        #[sysml::out_item]
        pub payload: {sys_pascal}{b}Item,
    }}

    #[sysml::interface]{spec_line}
    #[derive(Debug, Clone, Copy, Default)]
    pub struct {sys_pascal}{b}Link {{
        #[sysml::end]
        pub src: {sys_pascal}{b}Port,
        #[sysml::end]
        pub dst: Conjugated<{sys_pascal}{b}Port>,
    }}"""
        )

    # 5. Compile each subsystem via spec_to_rsysdsl.compile_spec_to_rust(..., stitch_opts=...)
    sub_modules: list[str] = []
    pkg_reg_lines: list[str] = []
    any_iso26262 = False
    any_std_pkgs: set[str] = set()

    for sname in sub_order:
        sinfo = sub_by_snake[sname]
        opts: dict = {
            "shared_pkg": f"{sys_pascal}SharedTypes",
            "shared_prefix": sys_pascal,
            "out_ports": sinfo["out_ports"],
            "in_ports": sinfo["in_ports"],
            "extra_satisfies": sinfo["extra_satisfies"],
        }
        sub_code, sub_errs = s2r.compile_spec_to_rust(sname, sinfo["spec"], stitch_opts=opts)
        if sub_errs:
            errors.extend(f"[{sname}] {e}" for e in sub_errs)
            continue
        any_iso26262 = any_iso26262 or bool(opts.get("uses_iso26262"))
        any_std_pkgs.update(opts.get("used_std_pkgs") or [])
        sub_modules.append(sub_code)
        pkg_reg_lines.extend(
            [
                f"        {sname}::types::sysml_package(),",
                f"        {sname}::requirements::sysml_package(),",
                f"        {sname}::subsystems::sysml_package(),",
                f"        {sname}::context::sysml_package(),",
            ]
        )

    if errors:
        return "", errors

    # 6. Emit MissionContext composing all subsystems and wiring inter_connections
    mission_ctx_imports = [f'#[sysml::import("{sys_pascal}SharedTypes::*")]'] if shared_sigs else []
    mission_ctx_uses = ["    use crate::shared_types::*;"] if shared_sigs else []
    mission_part_fields: list[str] = []
    for sname in sub_order:
        spascal = sub_by_snake[sname]["pascal"]
        mission_ctx_imports.append(f'#[sysml::import("{spascal}Context::*")]')
        mission_ctx_uses.append(f"    use crate::{sname}::context::{spascal}System;")
        mission_part_fields.append(f"        #[sysml::part]\n        pub {sname}: {spascal}System,")

    mission_conns: list[str] = []
    for ic in resolved_inter:
        s_snake = shared_sigs[ic["signal"]]["snake"]
        if ic.get("tbd_reason"):
            mission_conns.append(
                f'    #[sysml::connect(tbd = "{s2r.escape_str(ic["tbd_reason"])}", name = "{ic["name"]}", '
                f'from = {ic["from"]}.{s_snake}_out, to = {ic["to"]}.{s_snake}_in)]'
            )
        else:
            mission_conns.append(
                f'    #[sysml::connect(interface = {sys_pascal}{ic["signal"]}Link, name = "{ic["name"]}", '
                f'from = {ic["from"]}.{s_snake}_out, to = {ic["to"]}.{s_snake}_in)]'
            )

    std_use = "\nuse sysml_std::prelude::*;" if any_std_pkgs else ""
    iso_pkg_line = "\n    packages.push(sysml_emit::iso26262_metadata_package());" if any_iso26262 else ""
    shared_pkg_block = ""
    shared_pkg_reg = ""
    if shared_sigs:
        shared_pkg_block = f"""#[sysml::package(name = "{sys_pascal}SharedTypes")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod shared_types {{
    use super::*;

{chr(10).join(shared_types_lines)}
}}

"""
        shared_pkg_reg = "        shared_types::sysml_package(),\n"

    mission_req_block = ""
    mission_req_reg = ""
    if mission_req_lines:
        mission_req_block = f"""#[sysml::package(name = "{sys_pascal}MissionRequirements")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod mission_requirements {{
    use super::*;

{chr(10).join(mission_req_lines)}
}}

"""
        mission_req_reg = "        mission_requirements::sysml_package(),\n"

    rust_code = f"""//! `{sys_pascal}` multi-subsystem model (stitched by `stitch_subsystems.py`).
#![allow(unused_imports)]

use sysml_dsl::prelude::*;{std_use}

{shared_pkg_block}{mission_req_block}{chr(10).join(sub_modules)}

#[sysml::package(name = "{sys_pascal}MissionContext")]
{chr(10).join(mission_ctx_imports)}
pub mod mission_context {{
{chr(10).join(mission_ctx_uses)}
    use super::*;

    #[sysml::part]
{chr(10).join(mission_conns)}
    #[derive(Debug, Clone, Copy)]
    pub struct {sys_pascal}MissionSystem {{
{chr(10).join(mission_part_fields)}
    }}
}}

pub fn build_model() -> Model {{
    let mut packages = sysml_std::std_packages();{iso_pkg_line}
    packages.extend([
{shared_pkg_reg}{mission_req_reg}{chr(10).join(pkg_reg_lines)}
        mission_context::sysml_package(),
    ]);
    Model::new(packages)
}}

#[cfg(test)]
mod tests {{
    use super::*;

    #[test]
    fn stitched_model_builds_and_emits() {{
        let model = build_model();
        let sysml = sysml_emit::emit_model(&model);
        assert!(sysml.contains("package {sys_pascal}MissionContext"));
    }}
}}
"""
    return rust_code, []


def main() -> int:
    ap = argparse.ArgumentParser(description="Multi-subsystem JSON-Spec stitcher for large multi-subsystem rsysdsl models")
    ap.add_argument("--manifest", type=Path, required=True, help="Path to multi-subsystem manifest JSON")
    ap.add_argument("--dir", type=Path, default=None, help="Output out-of-source crate directory")
    ap.add_argument("--check", action="store_true", help="Run `rsysdsl check` on the stitched crate")
    ap.add_argument("--provider", choices=["ollama", "gemini"], default=None, help="Generate missing subsystem specs via LLM")
    ap.add_argument("--model", default=None, help="Model name when --provider is set")
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    args = ap.parse_args()

    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))

    # Optional per-subsystem LLM generation for entries that provide `task` instead of `spec`
    if args.provider:
        if not args.model:
            print("error: --model is required when --provider is set", file=sys.stderr)
            return 2
        api_key = os.environ.get("GEMINI_API_KEY", "")
        if args.provider == "gemini" and not api_key:
            print("error: set GEMINI_API_KEY", file=sys.stderr)
            return 2
        for sub in manifest.get("subsystems") or []:
            if "spec" in sub and sub["spec"]:
                continue
            task = sub.get("task")
            if not task:
                print(f"error: subsystem `{sub['name']}` has neither `spec` nor `task`", file=sys.stderr)
                return 2
            schema = s2r.select_active_schema(task)
            msgs = [{"role": "user", "content": f"Extract subsystem `{sub['name']}` into JSON:\n{task}"}]
            print(f"[stitch] generating subsystem `{sub['name']}` via {args.provider}/{args.model}...", file=sys.stderr, flush=True)
            if args.provider == "gemini":
                spec, _ = s2r.call_gemini_json(args.model, api_key, msgs, schema=schema)
            else:
                spec, _ = s2r.call_ollama_json(args.model, args.ollama_url, msgs, schema=schema)
            sub["spec"] = spec

    rust_code, errs = stitch_manifest_to_rust(manifest)
    if errs:
        print("stitch errors:\n" + "\n".join(f"- {e}" for e in errs), file=sys.stderr)
        return 1

    rsysdsl = s2r.find_rsysdsl_bin()
    snake = s2r.to_snake(manifest.get("system_name") or "mission_system")
    cleanup_tmp = args.dir is None
    crate_dir = args.dir if args.dir else Path(tempfile.mkdtemp(prefix=f"rsysdsl_stitch_{snake}_")) / snake
    try:
        subprocess.run([rsysdsl, "new", snake, "--dir", str(crate_dir)], check=True, capture_output=True)
        lock = s2r.REPO_ROOT / "Cargo.lock"
        if lock.is_file():
            shutil.copy2(lock, crate_dir / "Cargo.lock")
        (crate_dir / "src/lib.rs").write_text(rust_code, encoding="utf-8")
        print(f"Stitched crate written to: {crate_dir}")
        if args.check:
            chk = subprocess.run([rsysdsl, "check", str(crate_dir), "--format", "markdown"], capture_output=True, text=True)
            print((chk.stdout + chk.stderr).strip())
            return chk.returncode
        return 0
    finally:
        if cleanup_tmp:
            shutil.rmtree(crate_dir.parent, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
