#!/usr/bin/env python3
"""JSON-Spec -> rsysdsl deterministic compiler + grammar-constrained small-model agent.

Implements the 5 Core SysML v2 Ontology Templates as a strict JSON Schema:
  1. signals        -> #[sysml::item] + #[sysml::port] + #[sysml::interface] (+ abstract channel base if >=3)
  2. requirements   -> #[sysml::requirement] + #[sysml::rationale] + #[sysml::require_constraint] (limit/TBD + evidence)
  3. abstract_parts -> #[sysml::part(abstract)] (optional sysml-std specialization)
  4. parts          -> #[sysml::part] (optional specializes, typed SI attrs / TBDs / budget roles, ports, #[sysml::satisfy])
  5. connections    -> #[sysml::connect] (auto-wired Port <-> Conjugated<Port>)

Preserves 100% of the normal rsysdsl workflow: emits a standard out-of-source Rust crate
that passes `rsysdsl check` (rustc + emit + strict OMG stdlib audit + strict lint), and can
then be refined directly in Rust for states, calcs, ISO 26262 safety, or simulation.

Zero third-party Python dependencies (stdlib only).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

ALLOWED_SI_UNITS = ["W", "V", "A", "s", "m", "kg", "K", "Hz", "N", "Pa", "J", "dimensionless"]
STD_BASE_MAP = {
    "SensorBase": "SysmlStdElectronics",
    "Microcontroller": "SysmlStdElectronics",
    "PowerSource": "SysmlStdPower",
    "BatteryPack": "SysmlStdPower",
    "PowerConverter": "SysmlStdPower",
    "ElectricMotor": "SysmlStdMechanics",
    "ThermalEnclosure": "SysmlStdMechanics",
    "HmiPanel": "SysmlStdHmi",
}
ALLOWED_BUDGET_ROLES = ["", "mass", "power", "waste_heat", "cost", "latency"]

SPEC_SCHEMA: dict = {
    "type": "object",
    "required": ["signals", "requirements", "abstract_parts", "parts", "connections"],
    "properties": {
        "signals": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "object",
                "required": ["name", "unit"],
                "properties": {
                    "name": {"type": "string"},
                    "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                    "default_value": {"type": ["number", "null"]},
                },
            },
        },
        "requirements": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "object",
                "required": ["id", "name", "source", "metric", "op", "limit_value", "unit"],
                "properties": {
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "source": {"type": "string"},
                    "metric": {"type": "string"},
                    "op": {"type": "string", "enum": ["<=", ">="]},
                    "limit_value": {"type": ["number", "null"]},
                    "tbd_reason": {"type": ["string", "null"]},
                    "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                },
            },
        },
        "abstract_parts": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": {"type": "string"},
                    "std_base": {"type": "string", "enum": [""] + list(STD_BASE_MAP.keys())},
                    "attrs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["name", "unit"],
                            "properties": {
                                "name": {"type": "string"},
                                "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                                "value": {"type": ["number", "null"]},
                                "tbd_reason": {"type": ["string", "null"]},
                                "budget_role": {"type": "string", "enum": ALLOWED_BUDGET_ROLES},
                            },
                        },
                    },
                    "out_signals": {"type": "array", "items": {"type": "string"}},
                    "in_signals": {"type": "array", "items": {"type": "string"}},
                },
            },
        },
        "parts": {
            "type": "array",
            "minItems": 2,
            "items": {
                "type": "object",
                "required": ["name", "satisfies"],
                "properties": {
                    "name": {"type": "string"},
                    "specializes": {"type": ["string", "null"]},
                    "attrs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["name", "unit"],
                            "properties": {
                                "name": {"type": "string"},
                                "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                                "value": {"type": ["number", "null"]},
                                "tbd_reason": {"type": ["string", "null"]},
                                "budget_role": {"type": "string", "enum": ALLOWED_BUDGET_ROLES},
                            },
                        },
                    },
                    "out_signals": {"type": "array", "items": {"type": "string"}},
                    "in_signals": {"type": "array", "items": {"type": "string"}},
                    "satisfies": {"type": "array", "items": {"type": "string"}},
                },
            },
        },
        "connections": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "object",
                "required": ["name", "signal", "from_part", "to_part"],
                "properties": {
                    "name": {"type": "string"},
                    "signal": {"type": "string"},
                    "from_part": {"type": "string"},
                    "to_part": {"type": "string"},
                },
            },
        },
    },
}


def to_pascal(name: str) -> str:
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name)
    parts = [p for p in re.split(r"[^A-Za-z0-9]+", s) if p]
    out = "".join(p[:1].upper() + p[1:] for p in parts) or "Item"
    if out[0].isdigit():
        out = "N" + out
    return out


def to_snake(name: str) -> str:
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name)
    parts = [p.lower() for p in re.split(r"[^A-Za-z0-9]+", s) if p]
    out = "_".join(parts) or "item"
    if out[0].isdigit():
        out = "n_" + out
    return out


def to_camel(name: str) -> str:
    p = to_pascal(name)
    return p[:1].lower() + p[1:]


def fmt_float(v: float) -> str:
    s = f"{float(v)}"
    return s if ("." in s or "e" in s or "E" in s) else f"{s}.0"


def escape_str(s: str) -> str:
    return s.replace("\\", "\\\\").replace('"', '\\"')


def emit_attr_line(a: dict, indent: str = "        ") -> str:
    fname = to_snake(a["name"])
    unit = a.get("unit", "dimensionless")
    val = a.get("value")
    tbd = a.get("tbd_reason")
    budget = a.get("budget_role") or ""
    parts = []
    if budget:
        parts.append(f'budget = "{budget}"')
    if unit == "dimensionless":
        parts.append("dimensionless")
        if val is not None:
            parts.append(f"default = {fmt_float(val)}")
        else:
            reason = escape_str(tbd or "value not specified in source")
            parts.append(f'tbd_value = "{reason}"')
        return f"{indent}#[sysml::attr({', '.join(parts)})]\n{indent}pub {fname}: f64,"
    else:
        parts.append(f'unit = "{unit}"')
        if val is not None:
            parts.append(f"default = {fmt_float(val)}")
        else:
            reason = escape_str(tbd or "value not specified in source")
            parts.append(f'tbd_value = "{reason}"')
        return f"{indent}#[sysml::attr({', '.join(parts)})]\n{indent}pub {fname}: Quantity<f64>,"


def compile_spec_to_rust(system_name: str, spec: dict) -> tuple[str, list[str]]:
    """Deterministically compile a validated 5-template JSON spec into idiomatic rsysdsl Rust.

    Returns (rust_source, validation_errors). When validation_errors is non-empty, callers
    can feed those crisp errors back to the model to repair the JSON.
    """
    errors: list[str] = []
    pascal = to_pascal(system_name)
    snake = to_snake(system_name)

    signals = spec.get("signals") or []
    requirements = spec.get("requirements") or []
    abstract_parts = spec.get("abstract_parts") or []
    parts = spec.get("parts") or []
    connections = spec.get("connections") or []

    # Normalize signals
    sig_map: dict[str, dict] = {}
    for s in signals:
        base = to_pascal(s["name"])
        for suffix in ("Port", "Link", "Signal", "Item"):
            if base.endswith(suffix) and len(base) > len(suffix):
                base = base[: -len(suffix)]
        sig_map[base] = {
            "base": base,
            "snake": to_snake(base),
            "unit": s.get("unit", "W"),
            "default_value": s.get("default_value"),
        }

    def resolve_signal(raw: str) -> str | None:
        p = to_pascal(raw)
        if p in sig_map:
            return p
        for suffix in ("Port", "Link", "Signal", "Item"):
            if p.endswith(suffix) and p[: -len(suffix)] in sig_map:
                return p[: -len(suffix)]
        return None

    # Normalize requirements
    req_by_id: dict[str, dict] = {}
    for idx, r in enumerate(requirements):
        rid = r["id"].strip()
        # Keep requirement struct name a clean identifier (small models sometimes put prose in `name`).
        raw_name = re.sub(r"[^A-Za-z0-9_ ]+", " ", r["name"]).strip()
        words = [w for w in raw_name.split() if w and not w[0].isdigit()][:4]
        rname = to_pascal(" ".join(words)) if words else f"Requirement{idx + 1}"
        if not rname.endswith("Req") and not rname.endswith("Requirement"):
            rname += "Req"
        req_by_id[rid] = {**r, "id": rid, "struct": rname}

    reserved_type_names = {f"{pascal}System", f"{pascal}Channel"}
    for b in sig_map:
        reserved_type_names.update({f"{b}Item", f"{b}Port", f"{b}Link"})

    # Normalize abstract parts & parts
    abs_map: dict[str, dict] = {}
    used_std_pkgs: set[str] = set()
    for ap in abstract_parts:
        aname = to_pascal(ap["name"])
        if aname in reserved_type_names or aname.endswith("Port") or aname.endswith("Link"):
            continue
        std_base = ap.get("std_base") or ""
        if std_base in STD_BASE_MAP:
            used_std_pkgs.add(STD_BASE_MAP[std_base])
        abs_map[aname] = {
            "name": aname,
            "std_base": std_base,
            "attrs": ap.get("attrs") or [],
            "out_signals": [s for r in (ap.get("out_signals") or []) if (s := resolve_signal(r))],
            "in_signals": [s for r in (ap.get("in_signals") or []) if (s := resolve_signal(r))],
        }

    part_map: dict[str, dict] = {}
    satisfied_ids: set[str] = set()
    for p in parts:
        pname = to_pascal(p["name"])
        if pname in reserved_type_names or pname.endswith("Port") or pname.endswith("Link"):
            continue
        spec_parent = p.get("specializes") or ""
        if spec_parent:
            spec_parent = to_pascal(spec_parent)
            if spec_parent in STD_BASE_MAP:
                used_std_pkgs.add(STD_BASE_MAP[spec_parent])
            elif spec_parent not in abs_map:
                spec_parent = ""
        sat = [rid for rid in (p.get("satisfies") or []) if rid in req_by_id]
        satisfied_ids.update(sat)
        part_map[pname] = {
            "name": pname,
            "snake": to_snake(pname),
            "specializes": spec_parent,
            "attrs": p.get("attrs") or [],
            "out_signals": [s for r in (p.get("out_signals") or []) if (s := resolve_signal(r))],
            "in_signals": [s for r in (p.get("in_signals") or []) if (s := resolve_signal(r))],
            "satisfies": sat,
        }

    # Ensure every requirement is satisfied (assign orphans to first controller/part if needed? No — report error!)
    for rid in req_by_id:
        if rid not in satisfied_ids:
            errors.append(
                f"orphan requirement `{rid}`: add \"{rid}\" to `satisfies` on the realizing part."
            )

    # Validate connections & ensure endpoint ports exist on parts
    resolved_conns: list[dict] = []
    seen_conn_names: set[str] = set()
    for idx, c in enumerate(connections):
        fp = to_pascal(c["from_part"])
        tp = to_pascal(c["to_part"])
        sig = resolve_signal(c["signal"])
        if fp not in part_map:
            errors.append(f"connection `{c['name']}`: unknown from_part `{c['from_part']}`")
            continue
        if tp not in part_map:
            errors.append(f"connection `{c['name']}`: unknown to_part `{c['to_part']}`")
            continue
        if not sig:
            errors.append(f"connection `{c['name']}`: unknown signal `{c['signal']}`")
            continue
        if sig not in part_map[fp]["out_signals"]:
            part_map[fp]["out_signals"].append(sig)
        if sig not in part_map[tp]["in_signals"]:
            part_map[tp]["in_signals"].append(sig)
        cname = to_camel(c["name"] or f"conn{idx + 1}")
        while cname in seen_conn_names:
            cname = f"{cname}{idx + 1}"
        seen_conn_names.add(cname)
        resolved_conns.append({"name": cname, "signal": sig, "from": fp, "to": tp})

    if errors:
        return "", errors

    # --- Emit Layer 1: Types ---
    use_abstract_channel = len(sig_map) >= 3
    types_lines: list[str] = []
    if use_abstract_channel:
        types_lines.append(
            f"    #[sysml::interface(abstract)]\n    pub struct {pascal}Channel {{}}\n"
        )
    for sig in sig_map.values():
        base = sig["base"]
        prefix = f"{pascal}{base}"
        unit = sig["unit"]
        val = sig["default_value"]
        if unit == "dimensionless":
            val_tok = f"default = {fmt_float(val)}" if val is not None else 'tbd_value = "payload default not specified"'
            item_attr = f"        #[sysml::attr(dimensionless, {val_tok})]\n        pub value: f64,"
        else:
            val_tok = f"default = {fmt_float(val)}" if val is not None else 'tbd_value = "payload default not specified"'
            item_attr = f'        #[sysml::attr(unit = "{unit}", {val_tok})]\n        pub value: Quantity<f64>,'
        spec_line = f"    #[sysml::specializes({pascal}Channel)]\n" if use_abstract_channel else ""
        types_lines.append(
            f"""    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct {prefix}Item {{
{item_attr}
    }}

    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct {prefix}Port {{
        #[sysml::out_item]
        pub data: {prefix}Item,
    }}

    #[sysml::interface]
{spec_line}    pub struct {prefix}Link {{
        #[sysml::end]
        pub src: {prefix}Port,
        #[sysml::end]
        pub dst: Conjugated<{prefix}Port>,
    }}"""
        )

    # --- Emit Layer 2: Requirements ---
    req_lines: list[str] = []
    for r in req_by_id.values():
        metric = to_snake(r["metric"])
        op = r["op"]
        unit = r["unit"]
        src_doc = escape_str(r["source"])
        lim_val = r.get("limit_value")
        tbd = r.get("tbd_reason")
        if unit == "dimensionless":
            lim_attr = (
                f"default = {fmt_float(lim_val)}, dimensionless"
                if lim_val is not None
                else f'dimensionless, tbd_value = "{escape_str(tbd or "limit not stated in source")}"'
            )
            ev_attr = "dimensionless, evidence"
            ty = "f64"
        else:
            lim_attr = (
                f'default = {fmt_float(lim_val)}, unit = "{unit}"'
                if lim_val is not None
                else f'unit = "{unit}", tbd_value = "{escape_str(tbd or "limit not stated in source")}"'
            )
            ev_attr = f'unit = "{unit}", evidence'
            ty = "Quantity<f64>"
        req_lines.append(
            f"""    #[sysml::requirement(id = "{escape_str(r['id'])}")]
    #[sysml::rationale("Source: {src_doc}")]
    #[sysml::require_constraint(actual_{metric} {op} limit_{metric})]
    #[derive(Debug, Clone, Copy)]
    pub struct {r['struct']} {{
        #[sysml::attr({lim_attr})]
        pub limit_{metric}: {ty},
        #[sysml::attr({ev_attr})]
        pub actual_{metric}: {ty},
    }}"""
        )

    # --- Emit Layer 3: Subsystems ---
    sub_lines: list[str] = []
    sub_uses_si = False
    sub_uses_scalar = False
    for ap in abs_map.values():
        attrs = []
        for a in ap["attrs"]:
            if a.get("unit") == "dimensionless":
                sub_uses_scalar = True
            else:
                sub_uses_si = True
            attrs.append(emit_attr_line(a))
        for sig in ap["out_signals"]:
            attrs.append(f"        #[sysml::port]\n        pub {sig_map[sig]['snake']}_out: {pascal}{sig}Port,")
        for sig in ap["in_signals"]:
            attrs.append(f"        #[sysml::port]\n        pub {sig_map[sig]['snake']}_in: Conjugated<{pascal}{sig}Port>,")
        spec_hdr = f"    #[sysml::specializes({ap['std_base']})]\n" if ap["std_base"] else ""
        body = "\n".join(attrs)
        sub_lines.append(
            f"""    #[sysml::part(abstract)]
{spec_hdr}    #[derive(Debug, Clone, Copy)]
    pub struct {ap['name']} {{
{body}
    }}"""
        )

    for p in part_map.values():
        parent_out: set[str] = set()
        parent_in: set[str] = set()
        if p["specializes"] in abs_map:
            parent_out = set(abs_map[p["specializes"]]["out_signals"])
            parent_in = set(abs_map[p["specializes"]]["in_signals"])
        fields = []
        for a in p["attrs"]:
            if a.get("unit") == "dimensionless":
                sub_uses_scalar = True
            else:
                sub_uses_si = True
            fields.append(emit_attr_line(a))
        for sig in p["out_signals"]:
            redef = "(redefines)" if sig in parent_out else ""
            fields.append(f"        #[sysml::port{redef}]\n        pub {sig_map[sig]['snake']}_out: {pascal}{sig}Port,")
        for sig in p["in_signals"]:
            redef = "(redefines)" if sig in parent_in else ""
            fields.append(f"        #[sysml::port{redef}]\n        pub {sig_map[sig]['snake']}_in: Conjugated<{pascal}{sig}Port>,")
        hdrs = ["    #[sysml::part]"]
        if p["specializes"]:
            hdrs.append(f"    #[sysml::specializes({p['specializes']})]")
        for rid in p["satisfies"]:
            rstruct = req_by_id[rid]["struct"]
            hdrs.append(f'    #[sysml::satisfy(req = {rstruct}, id = "{escape_str(rid)}")]')
        hdrs.append("    #[derive(Debug, Clone, Copy)]")
        body = "\n".join(fields)
        sub_lines.append("\n".join(hdrs) + f"\n    pub struct {p['name']} {{\n{body}\n    }}")

    sub_imports = [f'#[sysml::import("{pascal}Types::*")]']
    if sub_uses_si:
        sub_imports.append('#[sysml::import("SI::*")]')
    if sub_uses_scalar:
        sub_imports.append('#[sysml::import("ScalarValues::*")]')
    for std_pkg in sorted(used_std_pkgs):
        sub_imports.append(f'#[sysml::import("{std_pkg}::*")]')

    # --- Emit Layer 4: Context ---
    conn_attrs = []
    for c in resolved_conns:
        f_snake = part_map[c["from"]]["snake"]
        t_snake = part_map[c["to"]]["snake"]
        s_snake = sig_map[c["signal"]]["snake"]
        conn_attrs.append(
            f'    #[sysml::connect(interface = {pascal}{c["signal"]}Link, name = "{c["name"]}", '
            f"from = {f_snake}.{s_snake}_out, to = {t_snake}.{s_snake}_in)]"
        )
    part_fields = [
        f"        #[sysml::part]\n        pub {p['snake']}: {p['name']},"
        for p in part_map.values()
    ]
    std_use = "\nuse sysml_std::prelude::*;" if used_std_pkgs else ""

    rust_code = f"""//! `{pascal}` system model (generated by `spec_to_rsysdsl.py` from JSON ontology spec).
#![allow(unused_imports)]

use sysml_dsl::prelude::*;{std_use}

#[sysml::package(name = "{pascal}Types")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod types {{
    use super::*;

{chr(10).join(types_lines)}
}}

#[sysml::package(name = "{pascal}Requirements")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod requirements {{
    use super::*;

{chr(10).join(req_lines)}
}}

#[sysml::package(name = "{pascal}Subsystems")]
{chr(10).join(sub_imports)}
pub mod subsystems {{
    use super::requirements::*;
    use super::types::*;
    use super::*;

{chr(10).join(sub_lines)}
}}

#[sysml::package(name = "{pascal}Context")]
#[sysml::import("{pascal}Types::*")]
#[sysml::import("{pascal}Subsystems::*")]
pub mod context {{
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
{chr(10).join(conn_attrs)}
    #[derive(Debug, Clone, Copy)]
    pub struct {pascal}System {{
{chr(10).join(part_fields)}
    }}
}}

pub fn build_model() -> Model {{
    let mut packages = sysml_std::std_packages();
    packages.extend([
        types::sysml_package(),
        requirements::sysml_package(),
        subsystems::sysml_package(),
        context::sysml_package(),
    ]);
    Model::new(packages)
}}

#[cfg(test)]
mod tests {{
    use super::*;

    #[test]
    fn model_builds_and_emits() {{
        let model = build_model();
        let sysml = sysml_emit::emit_model(&model);
        assert!(sysml.contains("package {pascal}Context"));
    }}
}}
"""
    return rust_code, []


def find_rsysdsl_bin() -> str:
    for candidate in (
        REPO_ROOT / "target/release/rsysdsl",
        REPO_ROOT / "target/debug/rsysdsl",
    ):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    which = shutil.which("rsysdsl")
    if which:
        return which
    raise RuntimeError("rsysdsl binary not found; build with `cargo build -p sysml-cli`")


def call_ollama_json(model: str, ollama_url: str, messages: list[dict[str, str]]) -> tuple[dict, dict]:
    url = f"{ollama_url.rstrip('/')}/api/chat"
    payload = {
        "model": model,
        "messages": messages,
        "stream": False,
        "think": False,
        "format": SPEC_SCHEMA,
        "options": {"temperature": 0.0, "num_ctx": 4096, "num_predict": 1200},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=300) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    elapsed = time.monotonic() - t0
    ec = data.get("eval_count", 0)
    ed = max(data.get("eval_duration", 1) / 1e9, 0.01)
    content = data.get("message", {}).get("content", "{}")
    return json.loads(content), {
        "elapsed_s": round(elapsed, 2),
        "gen_tokens": ec,
        "tok_s": round(ec / ed, 1),
    }


def call_gemini_json(model: str, api_key: str, messages: list[dict[str, str]]) -> tuple[dict, dict]:
    url = (
        f"https://generativelanguage.googleapis.com/v1beta/models/"
        f"{model}:generateContent?key={api_key}"
    )
    contents = [
        {"role": "user" if m["role"] == "user" else "model", "parts": [{"text": m["content"]}]}
        for m in messages
    ]
    payload = {
        "contents": contents,
        "generationConfig": {
            "temperature": 0.0,
            "responseMimeType": "application/json",
            "responseSchema": SPEC_SCHEMA,
        },
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=180) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    elapsed = time.monotonic() - t0
    text = "".join(p.get("text", "") for p in data["candidates"][0]["content"]["parts"])
    return json.loads(text), {"elapsed_s": round(elapsed, 2)}


def main() -> int:
    ap = argparse.ArgumentParser(description="Grammar-constrained JSON-spec -> rsysdsl POC")
    ap.add_argument("--provider", choices=["ollama", "gemini"], required=True)
    ap.add_argument("--model", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--task", required=True)
    ap.add_argument("--dir", type=Path, default=None)
    ap.add_argument("--max-retries", type=int, default=2)
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--out-dir", type=Path, default=None)
    args = ap.parse_args()

    api_key = os.environ.get("GEMINI_API_KEY", "")
    if args.provider == "gemini" and not api_key:
        print("error: set GEMINI_API_KEY", file=sys.stderr)
        return 2

    rsysdsl = find_rsysdsl_bin()
    snake = to_snake(args.name)
    cleanup_tmp = args.dir is None
    crate_dir = args.dir if args.dir else Path(tempfile.mkdtemp(prefix=f"rsysdsl_json_{snake}_")) / snake

    try:
        subprocess.run([rsysdsl, "new", snake, "--dir", str(crate_dir)], check=True, capture_output=True)
        lock = REPO_ROOT / "Cargo.lock"
        if lock.is_file():
            shutil.copy2(lock, crate_dir / "Cargo.lock")

        prompt = (
            "Extract the system architecture into the required JSON schema.\n"
            "Rules:\n"
            "- Never invent numbers: if a value is not in the task, set value/limit_value to null and explain in tbd_reason.\n"
            "- Every requirement `id` MUST appear in `satisfies` of the realizing part.\n"
            "- Every connection's `signal`, `from_part`, and `to_part` MUST match names in `signals` and `parts`.\n"
            "- If 2+ parts share structure, define an `abstract_parts` entry (optionally setting `std_base` if accurate).\n\n"
            f"TASK:\n{args.task}"
        )
        messages = [{"role": "user", "content": prompt}]
        t0 = time.monotonic()
        passed = False
        transcript = []
        last_spec: dict = {}
        elevate_proposals = 0

        for attempt in range(1, args.max_retries + 1):
            print(f"[{snake} attempt {attempt}/{args.max_retries}] generating JSON spec...", file=sys.stderr, flush=True)
            if args.provider == "gemini":
                spec, stats = call_gemini_json(args.model, api_key, messages)
            else:
                spec, stats = call_ollama_json(args.model, args.ollama_url, messages)
            last_spec = spec
            messages.append({"role": "assistant", "content": json.dumps(spec)})

            rust_code, errs = compile_spec_to_rust(snake, spec)
            if errs:
                diag = "JSON spec semantic errors:\n" + "\n".join(f"- {e}" for e in errs)
                transcript.append({"attempt": attempt, "stage": "spec", "ok": False, "stats": stats, "diag": diag})
                print(f"[{snake} attempt {attempt}] SPEC ERR ({stats.get('elapsed_s')}s): {errs}", file=sys.stderr, flush=True)
                messages.append({"role": "user", "content": f"Fix these JSON errors and output corrected JSON:\n{diag}"})
                continue

            (crate_dir / "src/lib.rs").write_text(rust_code, encoding="utf-8")
            chk = subprocess.run(
                [rsysdsl, "check", str(crate_dir), "--format", "markdown"],
                capture_output=True,
                text=True,
                check=False,
            )
            chk_out = (chk.stdout + chk.stderr).strip()
            ok = chk.returncode == 0
            transcript.append({"attempt": attempt, "stage": "check", "ok": ok, "stats": stats, "diag": chk_out})
            print(
                f"[{snake} attempt {attempt}] {'PASS' if ok else 'FAIL'} "
                f"({stats.get('elapsed_s')}s, {stats.get('gen_tokens', '-')} tok, {stats.get('tok_s', '-')} tok/s)",
                file=sys.stderr,
                flush=True,
            )
            if ok:
                passed = True
                sysml_path = crate_dir / "target" / f"{snake}.sysml"
                el = subprocess.run(
                    [rsysdsl, "elevate", "--files", str(sysml_path), "--format", "json"],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if el.returncode == 0:
                    elevate_proposals = int(json.loads(el.stdout).get("proposal_count", 0))
                break
            messages.append({"role": "user", "content": f"`rsysdsl check` failed:\n{chk_out}\nOutput corrected JSON."})

        summary = {
            "name": snake,
            "provider": args.provider,
            "model": args.model,
            "passed": passed,
            "attempts": len(transcript),
            "elapsed_s": round(time.monotonic() - t0, 2),
            "elevate_proposals_remaining": elevate_proposals,
            "crate_dir": str(crate_dir),
        }
        print(json.dumps(summary, indent=2))
        if args.out_dir:
            args.out_dir.mkdir(parents=True, exist_ok=True)
            (args.out_dir / "summary.json").write_text(json.dumps(summary, indent=2))
            (args.out_dir / "spec.json").write_text(json.dumps(last_spec, indent=2))
            (args.out_dir / "transcript.json").write_text(json.dumps(transcript, indent=2))
            shutil.copy2(crate_dir / "src/lib.rs", args.out_dir / "lib.rs")
        return 0 if passed else 1
    finally:
        if cleanup_tmp and not args.out_dir:
            shutil.rmtree(crate_dir.parent, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
