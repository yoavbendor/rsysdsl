#!/usr/bin/env python3
"""JSON-Spec -> rsysdsl deterministic compiler + grammar-constrained small-model agent.

Implements the 15-template SysML v2 ontology sweet spot as a strict JSON Schema
(with a modular `select_active_schema(task)` router so small models only see the
core templates plus the domain slices relevant to the task):
   1. signals             -> #[sysml::item] + #[sysml::port] + #[sysml::interface]
   2. requirements        -> #[sysml::requirement] + #[sysml::rationale] + #[sysml::require_constraint]
   3. abstract_parts      -> #[sysml::part(abstract)] (optional sysml-std specialization)
   4. parts               -> #[sysml::part] (specializes, multiplicity, recursive subparts/sub_connections,
                             typed SI attrs/TBDs/budget roles, ports, performs, satisfy + bind(...), fmea)
   5. connections         -> #[sysml::connect] (Port <-> Conjugated<Port>, or tbd = "...")
   6. variations          -> #[sysml::variation] + variation usage (trade-study / refute)
   7. state_machines      -> #[sysml::state] + #[sysml::transition] (with optional guards)
   8. sw_hw               -> SysmlStdSoftware ComputeNode / SwTask / BusChannel + #[sysml::allocate]
   9. enums               -> #[sysml::enum_def]
  10. actions             -> #[sysml::action] + #[sysml::perform]
  11. verifications       -> #[sysml::verification] + #[sysml::verify]
  12. safety_goals        -> #[sysml::safety_goal] (ISO 26262)
  13. asil_decompositions -> #[sysml::asil_decompose] + mutual #[sysml::independent]
  14. fmea & satisfy_bind -> #[sysml::fmea] on parts + #[sysml::satisfy(bind(...))]
  15. modular router      -> select_active_schema(task) keeps small-model prompts lean

Preserves 100% of the normal rsysdsl workflow: emits a standard out-of-source Rust crate
that passes `rsysdsl check` (rustc + emit + strict OMG stdlib audit + strict lint), and
supports optional Stage 2 JSON enrichment and Stage 3 free-Rust refinement with automatic
rollback on regression.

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
    "SwPartition": "SysmlStdSoftware",
    "AiComponent": "SysmlStdSoftware",
    "SafetyGuardrail": "SysmlStdSoftware",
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
                    "multiplicity": {"type": ["string", "null"]},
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
                    "subparts": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["field_name", "part_type"],
                            "properties": {
                                "field_name": {"type": "string"},
                                "part_type": {"type": "string"},
                                "multiplicity": {"type": ["string", "null"]},
                            },
                        },
                    },
                    "sub_connections": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["name", "signal", "from_subpart", "to_subpart"],
                            "properties": {
                                "name": {"type": "string"},
                                "signal": {"type": "string"},
                                "from_subpart": {"type": "string"},
                                "to_subpart": {"type": "string"},
                                "tbd_reason": {"type": ["string", "null"]},
                            },
                        },
                    },
                    "out_signals": {"type": "array", "items": {"type": "string"}},
                    "in_signals": {"type": "array", "items": {"type": "string"}},
                    "performs": {"type": "array", "items": {"type": "string"}},
                    "satisfies": {"type": "array", "items": {"type": "string"}},
                    "satisfy_bindings": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["req_id", "bindings"],
                            "properties": {
                                "req_id": {"type": "string"},
                                "bindings": {"type": "object", "additionalProperties": {"type": "string"}},
                            },
                        },
                    },
                    "fmea": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["failure_mode", "effect", "severity", "occurrence", "detection"],
                            "properties": {
                                "failure_mode": {"type": "string"},
                                "effect": {"type": "string"},
                                "severity": {"type": "integer", "minimum": 1, "maximum": 10},
                                "occurrence": {"type": "integer", "minimum": 1, "maximum": 10},
                                "detection": {"type": "integer", "minimum": 1, "maximum": 10},
                            },
                        },
                    },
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
                    "tbd_reason": {"type": ["string", "null"]},
                },
            },
        },
        # Template 6: Product-line variations (for trade-study / refute)
        "variations": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name", "base_part", "variants"],
                "properties": {
                    "name": {"type": "string"},
                    "base_part": {"type": "string"},
                    "variants": {
                        "type": "array",
                        "minItems": 2,
                        "items": {
                            "type": "object",
                            "required": ["label", "part"],
                            "properties": {
                                "label": {"type": "string"},
                                "part": {"type": "string"},
                            },
                        },
                    },
                },
            },
        },
        # Template 7: Operating-mode state machines
        "state_machines": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name", "subject_part", "initial_state", "states", "transitions"],
                "properties": {
                    "name": {"type": "string"},
                    "subject_part": {"type": "string"},
                    "initial_state": {"type": "string"},
                    "states": {"type": "array", "minItems": 2, "items": {"type": "string"}},
                    "transitions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["from_state", "on_event", "to_state"],
                            "properties": {
                                "from_state": {"type": "string"},
                                "on_event": {"type": "string"},
                                "to_state": {"type": "string"},
                                "guard": {"type": ["string", "null"]},
                            },
                        },
                    },
                },
            },
        },
        # Template 8: SW/HW/AI execution architecture (ComputeNode + SwTask + BusChannel + allocate)
        "sw_hw": {
            "type": "object",
            "properties": {
                "compute_nodes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["name", "cores", "max_utilization"],
                        "properties": {
                            "name": {"type": "string"},
                            "cores": {"type": "integer", "minimum": 1},
                            "max_utilization": {"type": "number"},
                        },
                    },
                },
                "sw_tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["name", "period_s", "deadline_s", "wcet_s", "allocated_to"],
                        "properties": {
                            "name": {"type": "string"},
                            "period_s": {"type": "number"},
                            "deadline_s": {"type": "number"},
                            "wcet_s": {"type": "number"},
                            "allocated_to": {"type": "string"},
                        },
                    },
                },
                "bus_channels": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["name", "latency_s"],
                        "properties": {
                            "name": {"type": "string"},
                            "latency_s": {"type": "number"},
                        },
                    },
                },
            },
        },
        # Template 9: Discrete typed enums
        "enums": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name", "variants"],
                "properties": {
                    "name": {"type": "string"},
                    "variants": {"type": "array", "minItems": 2, "items": {"type": "string"}},
                },
            },
        },
        # Template 10: Functional actions (allocated to parts via `performs`)
        "actions": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": {"type": "string"},
                    "doc": {"type": ["string", "null"]},
                },
            },
        },
        # Template 11: Verification cases (V&V traceability)
        "verifications": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name", "verifies_req_id"],
                "properties": {
                    "name": {"type": "string"},
                    "verifies_req_id": {"type": "string"},
                    "doc": {"type": ["string", "null"]},
                },
            },
        },
        # Template 12: ISO 26262 Safety Goals
        "safety_goals": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["id", "name", "source", "asil", "safe_state"],
                "properties": {
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "source": {"type": "string"},
                    "asil": {"type": "string", "enum": ["Qm", "AsilA", "AsilB", "AsilC", "AsilD"]},
                    "safe_state": {"type": "string"},
                    "ftti_ms": {"type": ["integer", "null"]},
                },
            },
        },
        # Template 13/14: ISO 26262 ASIL Decomposition (+ automatic mutual #[sysml::independent])
        "asil_decompositions": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["goal_id", "left_part", "left_asil", "right_part", "right_asil"],
                "properties": {
                    "goal_id": {"type": "string"},
                    "left_part": {"type": "string"},
                    "left_asil": {"type": "string", "enum": ["Qm", "AsilA", "AsilB", "AsilC", "AsilD"]},
                    "right_part": {"type": "string"},
                    "right_asil": {"type": "string", "enum": ["Qm", "AsilA", "AsilB", "AsilC", "AsilD"]},
                },
            },
        },
    },
}


def select_active_schema(task: str) -> dict:
    """Template 15 (Modular Router): keep small-model JSON Schema lean by activating only
    the optional ontology templates relevant to the user's task prompt."""
    t = task.lower()
    active_keys = {"signals", "requirements", "abstract_parts", "parts", "connections"}
    if any(k in t for k in ("variant", "option", "family", "pack", "trade")):
        active_keys.add("variations")
    if any(k in t for k in ("mode", "state", "fault", "transition", "idle", "cutoff")):
        active_keys.add("state_machines")
    if any(k in t for k in ("ecu", "mcu", "soc", "task", "wcet", "deadline", "bus", "can", "core", "partition")):
        active_keys.add("sw_hw")
    if any(k in t for k in ("enum", "discrete", "level")):
        active_keys.add("enums")
    if any(k in t for k in ("action", "function", "perform", "process")):
        active_keys.add("actions")
    if any(k in t for k in ("verify", "verification", "test case", "v&v")):
        active_keys.add("verifications")
    if any(k in t for k in ("asil", "fmea", "safety", "iso 26262", "ftti", "decompos", "guardrail")):
        active_keys.update({"safety_goals", "asil_decompositions"})
    return {
        "type": "object",
        "required": SPEC_SCHEMA["required"],
        "properties": {k: v for k, v in SPEC_SCHEMA["properties"].items() if k in active_keys},
    }

# Stage 2 focused schema: enrich parts with typed SI attrs, budget roles, and hierarchies.
ENRICH_SCHEMA: dict = {
    "type": "object",
    "required": ["part_attrs", "elevations"],
    "properties": {
        "part_attrs": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["part_name", "attrs"],
                "properties": {
                    "part_name": {"type": "string"},
                    "attrs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["name", "unit", "value"],
                            "properties": {
                                "name": {"type": "string"},
                                "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                                "value": {"type": ["number", "null"]},
                                "tbd_reason": {"type": ["string", "null"]},
                                "budget_role": {"type": "string", "enum": ALLOWED_BUDGET_ROLES},
                            },
                        },
                    },
                },
            },
        },
        "elevations": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["abstract_name", "std_base", "member_parts"],
                "properties": {
                    "abstract_name": {"type": "string"},
                    "std_base": {"type": "string", "enum": [""] + list(STD_BASE_MAP.keys())},
                    "member_parts": {"type": "array", "items": {"type": "string"}},
                },
            },
        },
    },
}

# Stage 2b focused schema: extract undecided parameters, protocols, and open limits as explicit @TBD.
TBD_SCHEMA: dict = {
    "type": "object",
    "required": ["tbd_attrs", "tbd_connections"],
    "properties": {
        "tbd_attrs": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["part_name", "name", "unit", "tbd_reason"],
                "properties": {
                    "part_name": {"type": "string"},
                    "name": {"type": "string"},
                    "unit": {"type": "string", "enum": ALLOWED_SI_UNITS},
                    "tbd_reason": {"type": "string"},
                    "budget_role": {"type": "string", "enum": ALLOWED_BUDGET_ROLES},
                },
            },
        },
        "tbd_connections": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["name", "from_part", "to_part", "tbd_reason"],
                "properties": {
                    "name": {"type": "string"},
                    "from_part": {"type": "string"},
                    "to_part": {"type": "string"},
                    "signal": {"type": ["string", "null"]},
                    "tbd_reason": {"type": "string"},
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


STD_INHERITED_ATTRS = {
    "mass": "mass",
    "rated_power": "ratedPower",
    "sample_rate": "sampleRate",
}


def emit_attr_line(a: dict, indent: str = "        ", has_std_ancestor: bool = False) -> str:
    fname = to_snake(a["name"])
    unit = a.get("unit", "dimensionless")
    val = a.get("value")
    tbd = a.get("tbd_reason")
    budget = a.get("budget_role") or ""
    parts = []
    if has_std_ancestor and fname in STD_INHERITED_ATTRS:
        parts.append(f'redefines = "{STD_INHERITED_ATTRS[fname]}"')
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


def compile_spec_to_rust(
    system_name: str, spec: dict, stitch_opts: dict | None = None
) -> tuple[str, list[str]]:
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

    # Normalize requirements + ISO 26262 safety goals
    req_by_id: dict[str, dict] = {}
    safety_goal_ids: set[str] = set()
    for idx, r in enumerate(requirements):
        rid = r["id"].strip()
        raw_name = re.sub(r"[^A-Za-z0-9_ ]+", " ", r["name"]).strip()
        words = [w for w in raw_name.split() if w and not w[0].isdigit()][:4]
        rname = to_pascal(" ".join(words)) if words else f"Requirement{idx + 1}"
        if not rname.endswith("Req") and not rname.endswith("Requirement"):
            rname += "Req"
        req_by_id[rid] = {**r, "id": rid, "struct": rname, "is_safety_goal": False}

    for idx, sg in enumerate(spec.get("safety_goals") or []):
        gid = sg["id"].strip()
        raw_name = re.sub(r"[^A-Za-z0-9_ ]+", " ", sg["name"]).strip()
        words = [w for w in raw_name.split() if w and not w[0].isdigit()][:4]
        gname = to_pascal(" ".join(words)) if words else f"SafetyGoal{idx + 1}"
        if not gname.endswith("Goal"):
            gname += "Goal"
        req_by_id[gid] = {**sg, "id": gid, "struct": gname, "is_safety_goal": True}
        safety_goal_ids.add(gid)

    uses_iso26262 = bool(
        safety_goal_ids
        or (spec.get("asil_decompositions") or [])
        or any(p.get("fmea") for p in parts)
    )

    reserved_type_names = {f"{pascal}System", f"{pascal}Channel"}
    for b in sig_map:
        reserved_type_names.update({f"{b}Item", f"{b}Port", f"{b}Link"})

    # Normalize actions & enums
    action_map: dict[str, dict] = {}
    for act in spec.get("actions") or []:
        aname = to_pascal(act["name"])
        if aname not in reserved_type_names:
            action_map[aname] = {"name": aname, "snake": to_snake(aname), "doc": act.get("doc")}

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
    nested_part_types: set[str] = set()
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
        bind_map: dict[str, dict[str, str]] = {}
        for sb in p.get("satisfy_bindings") or []:
            rid = sb["req_id"].strip()
            if rid in req_by_id:
                bind_map[rid] = sb.get("bindings") or {}
                if rid not in sat:
                    sat.append(rid)
        satisfied_ids.update(sat)
        subparts = []
        for sp in p.get("subparts") or []:
            sp_type = to_pascal(sp["part_type"])
            nested_part_types.add(sp_type)
            subparts.append(
                {
                    "field_name": to_snake(sp["field_name"]),
                    "part_type": sp_type,
                    "multiplicity": sp.get("multiplicity"),
                }
            )
        part_map[pname] = {
            "name": pname,
            "snake": to_snake(pname),
            "specializes": spec_parent,
            "multiplicity": p.get("multiplicity"),
            "attrs": p.get("attrs") or [],
            "subparts": subparts,
            "sub_connections": p.get("sub_connections") or [],
            "out_signals": [s for r in (p.get("out_signals") or []) if (s := resolve_signal(r))],
            "in_signals": [s for r in (p.get("in_signals") or []) if (s := resolve_signal(r))],
            "performs": [to_pascal(a) for a in (p.get("performs") or []) if to_pascal(a) in action_map],
            "satisfies": sat,
            "satisfy_bindings": bind_map,
            "fmea": p.get("fmea") or [],
            "independent_from": [],
        }

    # Deduplicate collisions where a small model lists the same name in both `abstract_parts`
    # and `parts` (e.g. `GimbalController` with `std_base: Microcontroller`): keep the concrete
    # part and carry over `std_base`, attrs, and signals from the duplicate abstract entry.
    for pname, pinfo in part_map.items():
        if pname in abs_map:
            dup = abs_map.pop(pname)
            if not pinfo["specializes"] and dup.get("std_base"):
                pinfo["specializes"] = dup["std_base"]
            existing_attrs = {to_snake(a["name"]) for a in pinfo["attrs"]}
            for a in dup.get("attrs") or []:
                if to_snake(a["name"]) not in existing_attrs:
                    pinfo["attrs"].append(a)
                    existing_attrs.add(to_snake(a["name"]))
            for s in dup.get("out_signals") or []:
                if s not in pinfo["out_signals"]:
                    pinfo["out_signals"].append(s)
            for s in dup.get("in_signals") or []:
                if s not in pinfo["in_signals"]:
                    pinfo["in_signals"].append(s)
            # Clear any self-specialization caused by the duplicate abstract name
            if pinfo["specializes"] == pname:
                pinfo["specializes"] = dup.get("std_base") or ""

    # Auto-register mutual #[sysml::independent(...)] pairs for ISO 26262 decompositions
    resolved_decomps: list[dict] = []
    for dec in spec.get("asil_decompositions") or []:
        gid = dec["goal_id"].strip()
        lp = to_pascal(dec["left_part"])
        rp = to_pascal(dec["right_part"])
        if gid in safety_goal_ids and lp in part_map and rp in part_map and lp != rp:
            if rp not in part_map[lp]["independent_from"]:
                part_map[lp]["independent_from"].append(rp)
            if lp not in part_map[rp]["independent_from"]:
                part_map[rp]["independent_from"].append(lp)
            resolved_decomps.append(
                {
                    "goal": req_by_id[gid]["struct"],
                    "left": lp,
                    "left_asil": dec["left_asil"],
                    "right": rp,
                    "right_asil": dec["right_asil"],
                }
            )

    # Ensure every requirement / safety goal is satisfied
    for rid in req_by_id:
        if rid not in satisfied_ids:
            errors.append(
                f"orphan requirement `{rid}`: add \"{rid}\" to `satisfies` on the realizing part."
            )

    # Ensure ports exist for nested sub_connections too
    for p in part_map.values():
        sp_by_field = {sp["field_name"]: sp["part_type"] for sp in p["subparts"]}
        for sc in p["sub_connections"]:
            f_field = to_snake(sc["from_subpart"])
            t_field = to_snake(sc["to_subpart"])
            sig = resolve_signal(sc["signal"])
            if f_field in sp_by_field and t_field in sp_by_field and sig:
                ft = sp_by_field[f_field]
                tt = sp_by_field[t_field]
                if ft in part_map and sig not in part_map[ft]["out_signals"]:
                    part_map[ft]["out_signals"].append(sig)
                if tt in part_map and sig not in part_map[tt]["in_signals"]:
                    part_map[tt]["in_signals"].append(sig)

    # Validate top-level connections & ensure endpoint ports exist on parts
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
        resolved_conns.append(
            {
                "name": cname,
                "signal": sig,
                "from": fp,
                "to": tp,
                "tbd_reason": c.get("tbd_reason"),
            }
        )

    if errors:
        return "", errors

    # --- Emit Layer 1: Types ---
    use_abstract_channel = len(sig_map) >= 3 or (stitch_opts is not None and len(sig_map) >= 1)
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

    # --- Template 9: Discrete typed enums ---
    for en in spec.get("enums") or []:
        ename = to_pascal(en["name"])
        variants = [to_pascal(v) for v in (en.get("variants") or [])]
        if len(variants) >= 2 and ename not in reserved_type_names:
            v_lines = "\n".join(f"        {v}," for v in variants)
            types_lines.append(
                f"    #[sysml::enum_def]\n    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n"
                f"    pub enum {ename} {{\n{v_lines}\n    }}"
            )

    # --- Emit Layer 2: Requirements + Safety Goals + Verifications ---
    req_lines: list[str] = []
    for r in req_by_id.values():
        if r.get("is_safety_goal"):
            src_doc = escape_str(r["source"])
            asil = r["asil"]
            safe_state = escape_str(r["safe_state"])
            ftti = r.get("ftti_ms")
            ftti_tok = f", ftti_ms = {int(ftti)}" if ftti is not None else ""
            req_lines.append(
                f"""    #[sysml::requirement(id = "{escape_str(r['id'])}")]
    #[sysml::rationale("Source: {src_doc}")]
    #[sysml::safety_goal(asil = {asil}, safe_state = "{safe_state}"{ftti_tok})]
    #[derive(Debug, Clone, Copy)]
    pub struct {r['struct']} {{}}"""
            )
            continue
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

    # --- Template 11: Verification cases ---
    for ver in spec.get("verifications") or []:
        vname = to_pascal(ver["name"])
        rid = ver["verifies_req_id"].strip()
        if rid in req_by_id:
            rstruct = req_by_id[rid]["struct"]
            doc_line = f"    /// {ver['doc']}\n" if ver.get("doc") else ""
            req_lines.append(
                f"{doc_line}    #[sysml::verification]\n"
                f"    #[sysml::verify(req = {rstruct})]\n"
                f"    #[derive(Debug, Clone, Copy)]\n"
                f"    pub struct {vname} {{}}"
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
            attrs.append(emit_attr_line(a, has_std_ancestor=bool(ap["std_base"])))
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

    # --- Template 10: Functional actions ---
    for act in action_map.values():
        doc_line = f"    /// {act['doc']}\n" if act.get("doc") else ""
        sub_lines.append(
            f"{doc_line}    #[sysml::action]\n    #[derive(Debug, Clone, Copy)]\n    pub struct {act['name']} {{}}"
        )

    for p in part_map.values():
        parent_out: set[str] = set()
        parent_in: set[str] = set()
        if p["specializes"] in abs_map:
            parent_out = set(abs_map[p["specializes"]]["out_signals"])
            parent_in = set(abs_map[p["specializes"]]["in_signals"])
        has_std = p["specializes"] in STD_BASE_MAP or (
            p["specializes"] in abs_map and bool(abs_map[p["specializes"]]["std_base"])
        )
        fields = []
        for a in p["attrs"]:
            if a.get("unit") == "dimensionless":
                sub_uses_scalar = True
            else:
                sub_uses_si = True
            fields.append(emit_attr_line(a, has_std_ancestor=has_std))
        # Nested subparts (multi-level hierarchy + multiplicity)
        sp_by_field: dict[str, str] = {}
        for sp in p["subparts"]:
            if sp["part_type"] in part_map:
                sp_by_field[sp["field_name"]] = sp["part_type"]
                mult_tok = f'(mult = "{escape_str(str(sp["multiplicity"]))}")' if sp.get("multiplicity") else ""
                fields.append(f"        #[sysml::part{mult_tok}]\n        pub {sp['field_name']}: {sp['part_type']},")
        for sig in p["out_signals"]:
            redef = "(redefines)" if sig in parent_out else ""
            fields.append(f"        #[sysml::port{redef}]\n        pub {sig_map[sig]['snake']}_out: {pascal}{sig}Port,")
        for sig in p["in_signals"]:
            redef = "(redefines)" if sig in parent_in else ""
            fields.append(f"        #[sysml::port{redef}]\n        pub {sig_map[sig]['snake']}_in: Conjugated<{pascal}{sig}Port>,")
        hdrs = ["    #[sysml::part]"]
        if p["specializes"]:
            hdrs.append(f"    #[sysml::specializes({p['specializes']})]")
        for act_name in p["performs"]:
            hdrs.append(f"    #[sysml::perform({action_map[act_name]['snake']}: {act_name})]")
        for ind in p["independent_from"]:
            hdrs.append(f"    #[sysml::independent({ind})]")
        for fm in p["fmea"]:
            hdrs.append(
                f'    #[sysml::fmea(failure_mode = "{escape_str(fm["failure_mode"])}", '
                f'effect = "{escape_str(fm["effect"])}", severity = {int(fm["severity"])}, '
                f'occurrence = {int(fm["occurrence"])}, detection = {int(fm["detection"])})]'
            )
        for rid in p["satisfies"]:
            rstruct = req_by_id[rid]["struct"]
            binds = p["satisfy_bindings"].get(rid)
            if binds:
                b_str = ", ".join(f"{k} = {v}" for k, v in binds.items())
                hdrs.append(f'    #[sysml::satisfy(req = {rstruct}, id = "{escape_str(rid)}", bind({b_str}))]')
            else:
                hdrs.append(f'    #[sysml::satisfy(req = {rstruct}, id = "{escape_str(rid)}")]')
        # Internal sub_connections between nested subparts
        for idx_sc, sc in enumerate(p["sub_connections"]):
            f_field = to_snake(sc["from_subpart"])
            t_field = to_snake(sc["to_subpart"])
            sig = resolve_signal(sc["signal"])
            if f_field in sp_by_field and t_field in sp_by_field and sig:
                sc_name = to_camel(sc["name"] or f"subConn{idx_sc + 1}")
                s_snake = sig_map[sig]["snake"]
                if sc.get("tbd_reason"):
                    hdrs.append(
                        f'    #[sysml::connect(tbd = "{escape_str(sc["tbd_reason"])}", name = "{sc_name}", '
                        f"from = {f_field}.{s_snake}_out, to = {t_field}.{s_snake}_in)]"
                    )
                else:
                    hdrs.append(
                        f'    #[sysml::connect(interface = {pascal}{sig}Link, name = "{sc_name}", '
                        f"from = {f_field}.{s_snake}_out, to = {t_field}.{s_snake}_in)]"
                    )
        hdrs.append("    #[derive(Debug, Clone, Copy)]")
        body = "\n".join(fields)
        sub_lines.append("\n".join(hdrs) + f"\n    pub struct {p['name']} {{\n{body}\n    }}")

    # --- Template 6: Product-line variations ---
    for v in spec.get("variations") or []:
        vname = to_pascal(v["name"])
        base = to_pascal(v["base_part"])
        if base not in abs_map:
            continue
        arms = []
        for arm in v.get("variants") or []:
            lbl = to_pascal(arm["label"])
            pt = to_pascal(arm["part"])
            if pt in part_map and part_map[pt]["specializes"] == base:
                arms.append(f"        {lbl}({pt}),")
        if len(arms) >= 2:
            sub_lines.append(
                f"    #[sysml::variation(of = {base})]\n"
                f"    #[derive(Debug, Clone, Copy)]\n"
                f"    pub enum {vname} {{\n" + "\n".join(arms) + "\n    }"
            )

    # --- Template 7: Operating-mode state machines (+ optional guards) ---
    emitted_events: set[str] = set()
    for sm in spec.get("state_machines") or []:
        sm_name = to_pascal(sm["name"])
        subj = to_pascal(sm["subject_part"])
        if subj not in part_map:
            continue
        states = [to_pascal(s) for s in (sm.get("states") or [])]
        if len(states) < 2:
            continue
        init_st = to_pascal(sm.get("initial_state") or states[0])
        if init_st not in states:
            init_st = states[0]
        trans_by_from: dict[str, list[tuple[str, str, str | None]]] = {s: [] for s in states}
        for tr in sm.get("transitions") or []:
            fs = to_pascal(tr["from_state"])
            ts = to_pascal(tr["to_state"])
            ev = to_pascal(tr["on_event"])
            if not ev.endswith("Event"):
                ev += "Event"
            if fs in trans_by_from and ts in trans_by_from:
                if ev not in emitted_events:
                    emitted_events.add(ev)
                    types_lines.append(
                        f"    #[sysml::item]\n    #[derive(Debug, Clone, Copy, Default)]\n    pub struct {ev} {{}}"
                    )
                trans_by_from[fs].append((ev, ts, tr.get("guard")))
        st_lines = []
        for st in states:
            if st == init_st:
                st_lines.append("        #[sysml::initial]")
            for ev, ts, guard in trans_by_from[st]:
                g_tok = f", guard = {guard}" if guard else ""
                st_lines.append(f"        #[sysml::transition(on = {ev}{g_tok}, to = {ts})]")
            st_lines.append(f"        {st},")
        sub_lines.append(
            f"    #[sysml::state(subject = {subj})]\n"
            f"    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n"
            f"    pub enum {sm_name} {{\n" + "\n".join(st_lines) + "\n    }"
        )

    # --- Template 8: SW/HW/AI execution architecture (ComputeNode + SwTask + BusChannel + allocate) ---
    sw_hw = spec.get("sw_hw") or {}
    compute_nodes: dict[str, str] = {}
    sw_tasks: dict[str, tuple[str, str]] = {}
    bus_channels: dict[str, str] = {}
    alloc_attrs: list[str] = []
    for cn in sw_hw.get("compute_nodes") or []:
        cname = to_pascal(cn["name"])
        if cname in part_map or cname in reserved_type_names:
            continue
        used_std_pkgs.add("SysmlStdSoftware")
        sub_uses_scalar = True
        cores = max(1, int(cn.get("cores", 1)))
        max_util = float(cn.get("max_utilization", 0.8))
        compute_nodes[cname] = to_snake(cname)
        sub_lines.append(
            f"""    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct {cname} {{
        #[sysml::attr(redefines = "cores", dimensionless, default = {cores})]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", dimensionless, default = {fmt_float(max_util)})]
        pub max_utilization: f64,
    }}"""
        )
    for tk in sw_hw.get("sw_tasks") or []:
        tname = to_pascal(tk["name"])
        target_node = to_pascal(tk["allocated_to"])
        if tname in part_map or tname in reserved_type_names or target_node not in compute_nodes:
            continue
        used_std_pkgs.add("SysmlStdSoftware")
        sub_uses_si = True
        period_s = float(tk.get("period_s", 0.05))
        deadline_s = float(tk.get("deadline_s", period_s))
        wcet_s = float(tk.get("wcet_s", min(deadline_s * 0.5, period_s * 0.5)))
        t_snake = to_snake(tname)
        sw_tasks[tname] = (t_snake, compute_nodes[target_node])
        sub_lines.append(
            f"""    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct {tname} {{
        #[sysml::attr(redefines = "period", default = {fmt_float(period_s)}, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = {fmt_float(deadline_s)}, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = {fmt_float(wcet_s)}, unit = "s")]
        pub wcet: Quantity<f64>,
    }}"""
        )
        alloc_attrs.append(
            f'    #[sysml::allocate(name = "{to_camel(tname)}To{target_node}", from = {t_snake}, to = {compute_nodes[target_node]})]'
        )
    for bc in sw_hw.get("bus_channels") or []:
        bname = to_pascal(bc["name"])
        if bname in part_map or bname in reserved_type_names:
            continue
        used_std_pkgs.add("SysmlStdSoftware")
        sub_uses_si = True
        lat_s = float(bc.get("latency_s", 0.002))
        bus_channels[bname] = to_snake(bname)
        sub_lines.append(
            f"""    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct {bname} {{
        #[sysml::attr(redefines = "latency", default = {fmt_float(lat_s)}, unit = "s")]
        pub latency: Quantity<f64>,
    }}"""
        )

    req_imports = ['#[sysml::import("ModelingMetadata::*")]', '#[sysml::import("ScalarValues::*")]', '#[sysml::import("SI::*")]']
    if uses_iso26262:
        req_imports.append('#[sysml::import("ISO26262Metadata::*")]')

    sub_imports = [f'#[sysml::import("{pascal}Types::*")]']
    if sub_uses_si:
        sub_imports.append('#[sysml::import("SI::*")]')
    if sub_uses_scalar:
        sub_imports.append('#[sysml::import("ScalarValues::*")]')
    if uses_iso26262:
        sub_imports.append('#[sysml::import("ISO26262Metadata::*")]')
    for std_pkg in sorted(used_std_pkgs):
        sub_imports.append(f'#[sysml::import("{std_pkg}::*")]')

    ctx_imports = [f'#[sysml::import("{pascal}Types::*")]', f'#[sysml::import("{pascal}Subsystems::*")]']
    if uses_iso26262:
        ctx_imports.append('#[sysml::import("ISO26262Metadata::*")]')
    if stitch_opts and (stitch_opts.get("out_ports") or stitch_opts.get("in_ports")):
        ctx_imports.append(f'#[sysml::import("{stitch_opts["shared_pkg"]}::*")]')

    # --- Emit Layer 4: Context ---
    conn_attrs = []
    for c in resolved_conns:
        f_snake = part_map[c["from"]]["snake"]
        t_snake = part_map[c["to"]]["snake"]
        s_snake = sig_map[c["signal"]]["snake"]
        if c.get("tbd_reason"):
            conn_attrs.append(
                f'    #[sysml::connect(tbd = "{escape_str(c["tbd_reason"])}", name = "{c["name"]}", '
                f"from = {f_snake}.{s_snake}_out, to = {t_snake}.{s_snake}_in)]"
            )
        else:
            conn_attrs.append(
                f'    #[sysml::connect(interface = {pascal}{c["signal"]}Link, name = "{c["name"]}", '
                f"from = {f_snake}.{s_snake}_out, to = {t_snake}.{s_snake}_in)]"
            )
    conn_attrs.extend(alloc_attrs)
    for dec in resolved_decomps:
        conn_attrs.append(
            f"    #[sysml::asil_decompose(goal = {dec['goal']}, left = {dec['left']}, "
            f"left_asil = {dec['left_asil']}, right = {dec['right']}, right_asil = {dec['right_asil']})]"
        )
    if stitch_opts:
        for req_pascal, req_id in stitch_opts.get("extra_satisfies") or []:
            conn_attrs.append(f'    #[sysml::satisfy(req = {req_pascal}, id = "{escape_str(req_id)}")]')

    part_fields = []
    for p in part_map.values():
        if p["name"] in nested_part_types:
            continue
        mult_tok = f'(mult = "{escape_str(str(p["multiplicity"]))}")' if p.get("multiplicity") else ""
        part_fields.append(f"        #[sysml::part{mult_tok}]\n        pub {p['snake']}: {p['name']},")
    for cname, c_snake in compute_nodes.items():
        part_fields.append(f"        #[sysml::part]\n        pub {c_snake}: {cname},")
    for tname, (t_snake, _) in sw_tasks.items():
        part_fields.append(f"        #[sysml::part]\n        pub {t_snake}: {tname},")
    for bname, b_snake in bus_channels.items():
        part_fields.append(f"        #[sysml::part]\n        pub {b_snake}: {bname},")
    if stitch_opts:
        sys_prefix = stitch_opts["shared_prefix"]
        for sig_base, sig_snake in stitch_opts.get("out_ports") or []:
            part_fields.append(f"        #[sysml::port]\n        pub {sig_snake}_out: {sys_prefix}{sig_base}Port,")
        for sig_base, sig_snake in stitch_opts.get("in_ports") or []:
            part_fields.append(
                f"        #[sysml::port]\n        pub {sig_snake}_in: Conjugated<{sys_prefix}{sig_base}Port>,"
            )
    std_use = "\nuse sysml_std::prelude::*;" if used_std_pkgs else ""
    iso_pkg_line = "\n    packages.push(sysml_emit::iso26262_metadata_package());" if uses_iso26262 else ""
    ctx_req_use = "\n    use super::requirements::*;" if resolved_decomps else ""
    ctx_extra_uses = ""
    if stitch_opts:
        if stitch_opts.get("out_ports") or stitch_opts.get("in_ports"):
            ctx_extra_uses += "\n    use crate::shared_types::*;"
        if stitch_opts.get("extra_satisfies"):
            ctx_extra_uses += "\n    use crate::mission_requirements::*;"

    packages_body = f"""#[sysml::package(name = "{pascal}Types")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod types {{
    use super::*;

{chr(10).join(types_lines)}
}}

#[sysml::package(name = "{pascal}Requirements")]
{chr(10).join(req_imports)}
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
{chr(10).join(ctx_imports)}
pub mod context {{{ctx_req_use}{ctx_extra_uses}
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
{chr(10).join(conn_attrs)}
    #[derive(Debug, Clone, Copy)]
    pub struct {pascal}System {{
{chr(10).join(part_fields)}
    }}
}}"""

    if stitch_opts is not None:
        stitch_opts["uses_iso26262"] = uses_iso26262
        stitch_opts["used_std_pkgs"] = sorted(used_std_pkgs)
        stitch_opts["pascal"] = pascal
        stitch_opts["snake"] = snake
        indented = "\n".join(f"    {line}" if line else "" for line in packages_body.splitlines())
        sub_mod = f"""pub mod {snake} {{
    use super::*;

{indented}
}}"""
        return sub_mod, []

    rust_code = f"""//! `{pascal}` system model (generated by `spec_to_rsysdsl.py` from JSON ontology spec).
#![allow(unused_imports)]

use sysml_dsl::prelude::*;{std_use}

{packages_body}

pub fn build_model() -> Model {{
    let mut packages = sysml_std::std_packages();{iso_pkg_line}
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


def apply_enrichment(spec: dict, enrich: dict) -> dict:
    """Merge Stage 2 `part_attrs` and `elevations` into a copy of `spec`."""
    merged = json.loads(json.dumps(spec))
    parts_by_name = {to_pascal(p["name"]): p for p in merged.get("parts") or []}
    abs_by_name = {to_pascal(a["name"]): a for a in merged.get("abstract_parts") or []}

    for item in enrich.get("part_attrs") or []:
        pname = to_pascal(item["part_name"])
        if pname not in parts_by_name:
            continue
        part = parts_by_name[pname]
        existing = {to_snake(a["name"]) for a in (part.get("attrs") or [])}
        part.setdefault("attrs", [])
        for a in item.get("attrs") or []:
            if to_snake(a["name"]) not in existing:
                part["attrs"].append(a)
                existing.add(to_snake(a["name"]))

    for el in enrich.get("elevations") or []:
        aname = to_pascal(el["abstract_name"])
        members = [to_pascal(m) for m in (el.get("member_parts") or []) if to_pascal(m) in parts_by_name]
        if not members:
            continue
        if aname not in abs_by_name:
            entry = {
                "name": aname,
                "std_base": el.get("std_base") or "",
                "attrs": [],
                "out_signals": [],
                "in_signals": [],
            }
            merged.setdefault("abstract_parts", []).append(entry)
            abs_by_name[aname] = entry
        for m in members:
            if not parts_by_name[m].get("specializes"):
                parts_by_name[m]["specializes"] = aname
    return merged


def apply_tbd_extraction(spec: dict, tbd_obj: dict) -> dict:
    """Merge Stage 2b undecided attributes (`value: None, tbd_reason`) and TBD connections."""
    merged = json.loads(json.dumps(spec))
    parts_by_name = {to_pascal(p["name"]): p for p in merged.get("parts") or []}
    default_sig = (merged.get("signals") or [{}])[0].get("name", "Signal")

    for item in tbd_obj.get("tbd_attrs") or []:
        pname = to_pascal(item["part_name"])
        reason = (item.get("tbd_reason") or "").strip()
        if pname not in parts_by_name or not reason:
            continue
        part = parts_by_name[pname]
        existing = {to_snake(a["name"]) for a in (part.get("attrs") or [])}
        aname_snake = to_snake(item["name"])
        if aname_snake in existing:
            continue
        part.setdefault("attrs", []).append(
            {
                "name": item["name"],
                "unit": item.get("unit") or "dimensionless",
                "value": None,
                "tbd_reason": reason,
                "budget_role": item.get("budget_role") or "",
            }
        )

    existing_conns = merged.setdefault("connections", [])
    existing_conn_names = {to_camel(c["name"]) for c in existing_conns}
    for tc in tbd_obj.get("tbd_connections") or []:
        fp = to_pascal(tc["from_part"])
        tp = to_pascal(tc["to_part"])
        reason = (tc.get("tbd_reason") or "").strip()
        if fp not in parts_by_name or tp not in parts_by_name or fp == tp or not reason:
            continue
        cname = to_camel(tc["name"])
        if cname in existing_conn_names:
            cname = f"{cname}Tbd"
        if cname in existing_conn_names:
            continue
        existing_conns.append(
            {
                "name": cname,
                "signal": tc.get("signal") or default_sig,
                "from_part": fp,
                "to_part": tp,
                "tbd_reason": reason,
            }
        )
        existing_conn_names.add(cname)

    return merged


def call_ollama_json(
    model: str, ollama_url: str, messages: list[dict[str, str]], schema: dict = SPEC_SCHEMA
) -> tuple[dict, dict]:
    url = f"{ollama_url.rstrip('/')}/api/chat"
    payload = {
        "model": model,
        "messages": messages,
        "stream": False,
        "think": False,
        "format": schema,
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


def call_gemini_json(
    model: str, api_key: str, messages: list[dict[str, str]], schema: dict = SPEC_SCHEMA
) -> tuple[dict, dict]:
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
            "responseSchema": schema,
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


def call_llm_text(
    provider: str, model: str, api_key: str, ollama_url: str, messages: list[dict[str, str]]
) -> tuple[str, dict]:
    if provider == "gemini":
        url = (
            f"https://generativelanguage.googleapis.com/v1beta/models/"
            f"{model}:generateContent?key={api_key}"
        )
        contents = [
            {"role": "user" if m["role"] == "user" else "model", "parts": [{"text": m["content"]}]}
            for m in messages
        ]
        payload = {"contents": contents, "generationConfig": {"temperature": 0.0}}
        req = urllib.request.Request(
            url,
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        t0 = time.monotonic()
        with urllib.request.urlopen(req, timeout=180) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        text = "".join(p.get("text", "") for p in data["candidates"][0]["content"]["parts"])
        return text, {"elapsed_s": round(time.monotonic() - t0, 2)}
    url = f"{ollama_url.rstrip('/')}/api/chat"
    payload = {
        "model": model,
        "messages": messages,
        "stream": False,
        "think": False,
        "options": {"temperature": 0.0, "num_ctx": 8192, "num_predict": 2000},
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
    return data.get("message", {}).get("content", ""), {
        "elapsed_s": round(elapsed, 2),
        "gen_tokens": ec,
        "tok_s": round(ec / ed, 1),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Grammar-constrained 15-template JSON-spec -> rsysdsl compiler & agent")
    ap.add_argument("--provider", choices=["ollama", "gemini"], required=True)
    ap.add_argument("--model", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--task", required=True)
    ap.add_argument("--dir", type=Path, default=None)
    ap.add_argument("--max-retries", type=int, default=2)
    ap.add_argument("--no-enrich", action="store_true", help="Skip Stage 2 attribute & hierarchy enrichment pass")
    ap.add_argument("--no-tbd", action="store_true", help="Skip Stage 2b @TBD gap-extraction pass")
    ap.add_argument(
        "--free-rust-goal",
        default=None,
        help="Optional Stage 3 free-Rust refinement goal (e.g. add #[sysml::calc] or compound guards) with rollback",
    )
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--out-dir", type=Path, default=None)
    args = ap.parse_args()

    api_key = os.environ.get("GEMINI_API_KEY", "")
    if args.provider == "gemini" and not api_key:
        print("error: set GEMINI_API_KEY", file=sys.stderr)
        return 2

    def call_json(msgs: list[dict[str, str]], schema: dict) -> tuple[dict, dict]:
        if args.provider == "gemini":
            return call_gemini_json(args.model, api_key, msgs, schema=schema)
        return call_ollama_json(args.model, args.ollama_url, msgs, schema=schema)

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
            "- If 2+ parts share structure, define an `abstract_parts` entry (optionally setting `std_base` if accurate).\n"
            "- Use optional `variations`, `state_machines`, or `sw_hw` when the task mentions variants, operating modes, or SW tasks/ECUs.\n\n"
            f"TASK:\n{args.task}"
        )
        messages = [{"role": "user", "content": prompt}]
        t0 = time.monotonic()
        passed = False
        enriched = False
        tbd_extracted = False
        free_rust_applied = False
        transcript = []
        last_spec: dict = {}
        elevate_proposals = 0

        active_schema = select_active_schema(args.task)

        # Stage 1: Modular 15-template JSON spec -> rsysdsl check
        for attempt in range(1, args.max_retries + 1):
            print(f"[{snake} stage1 attempt {attempt}/{args.max_retries}] generating JSON spec...", file=sys.stderr, flush=True)
            spec, stats = call_json(messages, active_schema)
            last_spec = spec
            messages.append({"role": "assistant", "content": json.dumps(spec)})

            rust_code, errs = compile_spec_to_rust(snake, spec)
            if errs:
                diag = "JSON spec semantic errors:\n" + "\n".join(f"- {e}" for e in errs)
                transcript.append({"stage": "stage1_spec", "attempt": attempt, "ok": False, "stats": stats, "diag": diag})
                print(f"[{snake} stage1 attempt {attempt}] SPEC ERR ({stats.get('elapsed_s')}s): {errs}", file=sys.stderr, flush=True)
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
            transcript.append({"stage": "stage1_check", "attempt": attempt, "ok": ok, "stats": stats, "diag": chk_out})
            print(
                f"[{snake} stage1 attempt {attempt}] {'PASS' if ok else 'FAIL'} "
                f"({stats.get('elapsed_s')}s, {stats.get('gen_tokens', '-')} tok, {stats.get('tok_s', '-')} tok/s)",
                file=sys.stderr,
                flush=True,
            )
            if ok:
                passed = True
                break
            messages.append({"role": "user", "content": f"`rsysdsl check` failed:\n{chk_out}\nOutput corrected JSON."})

        # Stage 2: Focused Attribute, Budget-Role & Hierarchy Enrichment (with safe rollback)
        if passed and not args.no_enrich:
            saved_rust = (crate_dir / "src/lib.rs").read_text(encoding="utf-8")
            enrich_prompt = (
                "Enrich the existing parts with physical attributes (`attrs` with SI units and optional `budget_role`: "
                "mass/power/cost/latency) stated in the TASK, and group any 2+ sibling parts under an `elevations` abstract parent.\n"
                "NEVER invent numbers: use `value: null` + `tbd_reason` when not stated in the TASK.\n\n"
                f"TASK:\n{args.task}\n\n"
                f"EXISTING PARTS:\n{json.dumps([p['name'] for p in last_spec.get('parts') or []])}"
            )
            print(f"[{snake} stage2] enriching attrs & hierarchies...", file=sys.stderr, flush=True)
            enrich_obj, e_stats = call_json([{"role": "user", "content": enrich_prompt}], ENRICH_SCHEMA)
            merged_spec = apply_enrichment(last_spec, enrich_obj)
            merged_rust, m_errs = compile_spec_to_rust(snake, merged_spec)
            if not m_errs:
                (crate_dir / "src/lib.rs").write_text(merged_rust, encoding="utf-8")
                chk2 = subprocess.run(
                    [rsysdsl, "check", str(crate_dir), "--format", "markdown"],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if chk2.returncode == 0:
                    enriched = True
                    last_spec = merged_spec
                    transcript.append({"stage": "stage2_enrich", "ok": True, "stats": e_stats, "diag": chk2.stdout.strip()})
                    print(f"[{snake} stage2] PASS ({e_stats.get('elapsed_s')}s)", file=sys.stderr, flush=True)
                else:
                    (crate_dir / "src/lib.rs").write_text(saved_rust, encoding="utf-8")
                    transcript.append({"stage": "stage2_enrich", "ok": False, "stats": e_stats, "diag": (chk2.stdout + chk2.stderr).strip()})
                    print(f"[{snake} stage2] ROLLED BACK ({e_stats.get('elapsed_s')}s)", file=sys.stderr, flush=True)
            else:
                transcript.append({"stage": "stage2_enrich", "ok": False, "stats": e_stats, "diag": str(m_errs)})

        # Stage 2b: Focused @TBD Gap-Extraction pass (prevents small models from silently omitting undecided specs)
        tbd_keywords = ("tbd", "undecided", "not decided", "not yet", "unknown", "unspecified", "pending", "to be determined")
        if passed and not args.no_tbd and any(k in args.task.lower() for k in tbd_keywords):
            saved_rust = (crate_dir / "src/lib.rs").read_text(encoding="utf-8")
            tbd_prompt = (
                "Audit the TASK for any parameters, ratings, or bus/link protocols that are explicitly undecided, "
                "unspecified, or marked TBD.\n"
                "Emit ONLY those undecided items in `tbd_attrs` (with SI `unit` and concise `tbd_reason`) and "
                "`tbd_connections` (with `from_part`, `to_part`, and `tbd_reason`).\n"
                "Do NOT invent numbers and do NOT repeat already-known parameters.\n\n"
                f"TASK:\n{args.task}\n\n"
                f"EXISTING PARTS:\n{json.dumps([p['name'] for p in last_spec.get('parts') or []])}"
            )
            print(f"[{snake} stage2b] extracting explicit @TBD gaps...", file=sys.stderr, flush=True)
            tbd_obj, t_stats = call_json([{"role": "user", "content": tbd_prompt}], TBD_SCHEMA)
            if (tbd_obj.get("tbd_attrs") or []) or (tbd_obj.get("tbd_connections") or []):
                tbd_spec = apply_tbd_extraction(last_spec, tbd_obj)
                tbd_rust, t_errs = compile_spec_to_rust(snake, tbd_spec)
                if not t_errs:
                    (crate_dir / "src/lib.rs").write_text(tbd_rust, encoding="utf-8")
                    chk_tbd = subprocess.run(
                        [rsysdsl, "check", str(crate_dir), "--format", "markdown"],
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                    if chk_tbd.returncode == 0:
                        tbd_extracted = True
                        last_spec = tbd_spec
                        transcript.append({"stage": "stage2b_tbd", "ok": True, "stats": t_stats, "diag": chk_tbd.stdout.strip()})
                        print(f"[{snake} stage2b] PASS ({t_stats.get('elapsed_s')}s)", file=sys.stderr, flush=True)
                    else:
                        (crate_dir / "src/lib.rs").write_text(saved_rust, encoding="utf-8")
                        transcript.append({"stage": "stage2b_tbd", "ok": False, "stats": t_stats, "diag": (chk_tbd.stdout + chk_tbd.stderr).strip()})
                        print(f"[{snake} stage2b] ROLLED BACK ({t_stats.get('elapsed_s')}s)", file=sys.stderr, flush=True)
                else:
                    transcript.append({"stage": "stage2b_tbd", "ok": False, "stats": t_stats, "diag": str(t_errs)})

        # Stage 3 (optional): Free Rust refinement (e.g. #[sysml::calc], compound guards) with safe rollback
        if passed and args.free_rust_goal:
            saved_rust = (crate_dir / "src/lib.rs").read_text(encoding="utf-8")
            s3_prompt = (
                f"Refine the compiling `rsysdsl` model below to achieve this goal:\n{args.free_rust_goal}\n\n"
                "Return the COMPLETE updated `src/lib.rs` inside one ```rust ... ``` block.\n\n"
                f"```rust\n{saved_rust}\n```"
            )
            print(f"[{snake} stage3] applying free-Rust goal...", file=sys.stderr, flush=True)
            reply, s3_stats = call_llm_text(args.provider, args.model, api_key, args.ollama_url, [{"role": "user", "content": s3_prompt}])
            blocks = re.findall(r"```(?:rust|rs)?\s*\n(.*?)```", reply, flags=re.DOTALL)
            if blocks:
                (crate_dir / "src/lib.rs").write_text(max(blocks, key=len).strip() + "\n", encoding="utf-8")
                chk3 = subprocess.run(
                    [rsysdsl, "check", str(crate_dir), "--format", "markdown"],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if chk3.returncode == 0:
                    free_rust_applied = True
                    transcript.append({"stage": "stage3_free_rust", "ok": True, "stats": s3_stats, "diag": chk3.stdout.strip()})
                else:
                    (crate_dir / "src/lib.rs").write_text(saved_rust, encoding="utf-8")
                    transcript.append({"stage": "stage3_free_rust", "ok": False, "stats": s3_stats, "diag": (chk3.stdout + chk3.stderr).strip()})

        if passed:
            sysml_path = crate_dir / "target" / f"{snake}.sysml"
            el = subprocess.run(
                [rsysdsl, "elevate", "--files", str(sysml_path), "--format", "json"],
                capture_output=True,
                text=True,
                check=False,
            )
            if el.returncode == 0:
                elevate_proposals = int(json.loads(el.stdout).get("proposal_count", 0))

        summary = {
            "name": snake,
            "provider": args.provider,
            "model": args.model,
            "passed": passed,
            "stage2_enriched": enriched,
            "stage2b_tbd_extracted": tbd_extracted,
            "stage3_free_rust_applied": free_rust_applied,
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
