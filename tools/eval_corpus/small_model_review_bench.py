#!/usr/bin/env python3
"""Benchmark small LLMs (gemma4:e2b, gemini-flash-latest) evaluating SysML v2 models.

Compares:
  - `raw_sysml`:    LLM reads raw .sysml text directly (no rsysdsl review tool)
  - `with_review`:  LLM reads EVAL_SKILL.md + `rsysdsl review --format markdown` dossier

Evaluates on 15 models:
  - 10 curated public SysML v2 models from /tmp/sysml_eval_corpus/
  - 5 deterministic seeded-defect SysML v2 models
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CORPUS_DIR = Path("/tmp/sysml_eval_corpus")
DEFAULT_BIN = REPO_ROOT / "target" / "debug" / "rsysdsl"
EVAL_SKILL_PATH = REPO_ROOT / ".agents" / "skills" / "rsysdsl-modeling" / "EVAL_SKILL.md"

SEEDED_DEFECTS: dict[str, dict] = {
    "defect_orphan_req": {
        "description": "Orphan requirement never satisfied by any part",
        "expected_codes": ["orphan_requirement", "unverified_requirement"],
        "sysml": """package DefectOrphanReq {
    private import ScalarValues::*;

    requirement def MaxTempReq {
        doc /* Operating temperature must stay below 350 K. */
        attribute maxTemp : Real default 350.0;
    }

    part def ThermalController {
        attribute measuredTemp : Real default 320.0;
    }

    part def SystemContext {
        part ctrl : ThermalController;
    }
}
""",
    },
    "defect_duplicate_parts": {
        "description": "Duplicate sibling part definitions with identical attributes and ports",
        "expected_codes": ["duplicate_part_def", "duplicate_parts"],
        "sysml": """package DefectDuplicateParts {
    private import ScalarValues::*;

    port def SignalPort {
        attribute voltage : Real default 5.0;
    }

    part def LeftSensor {
        attribute sampleRate : Real default 100.0;
        attribute accuracy : Real default 0.01;
        attribute powerW : Real default 0.5;
        port sig : SignalPort;
    }

    part def RightSensor {
        attribute sampleRate : Real default 100.0;
        attribute accuracy : Real default 0.01;
        attribute powerW : Real default 0.5;
        port sig : SignalPort;
    }

    part def SensorRig {
        part left : LeftSensor;
        part right : RightSensor;
    }
}
""",
    },
    "defect_unconnected_ports": {
        "description": "Two sibling parts in an assembly with unconnected ports",
        "expected_codes": ["unconnected_port", "unused_port"],
        "sysml": """package DefectUnconnectedPorts {
    private import ScalarValues::*;

    item def PowerFlow {
        attribute watts : Real default 12.0;
    }

    port def PowerOutPort {
        out item pwr : PowerFlow;
    }

    part def SupplyUnit {
        port pOut : PowerOutPort;
    }

    part def LoadUnit {
        port pIn : ~PowerOutPort;
    }

    part def PowerAssembly {
        part supply : SupplyUnit;
        part load : LoadUnit;
    }
}
""",
    },
    "defect_unresolved_typo": {
        "description": "Typo in specialized parent name (PumpPlatfrom vs PumpPlatform)",
        "expected_codes": ["validation_error"],
        "expected_hint_substr": "PumpPlatform",
        "sysml": """package DefectUnresolvedTypo {
    private import ScalarValues::*;

    abstract part def PumpPlatform {
        attribute ratedFlow : Real default 2.5;
    }

    part def BoosterPump :> PumpPlatfrom {
        attribute boostPressure : Real default 4.0;
    }
}
""",
    },
    "defect_unperformed_action": {
        "description": "Action definition never performed by any part",
        "expected_codes": ["unperformed_action"],
        "sysml": """package DefectUnperformedAction {
    private import ScalarValues::*;

    action def CalibrateSensor {
        doc /* Periodic zero-point calibration routine. */
    }

    part def ImuModule {
        attribute bias : Real default 0.001;
    }

    part def FlightUnit {
        part imu : ImuModule;
    }
}
""",
    },
}


def materialize_seeded_defects(out_dir: Path) -> list[dict]:
    d = out_dir / "seeded_defects"
    d.mkdir(parents=True, exist_ok=True)
    rows = []
    for mid, spec in SEEDED_DEFECTS.items():
        p = d / f"{mid}.sysml"
        p.write_text(spec["sysml"], encoding="utf-8")
        rows.append(
            {
                "id": mid,
                "path": str(p),
                "is_seeded": True,
                "description": spec["description"],
                "expected_codes": spec.get("expected_codes", []),
                "expected_hint_substr": spec.get("expected_hint_substr"),
            }
        )
    return rows


def run_review(rsysdsl_bin: Path, sysml_path: Path) -> tuple[dict, str]:
    pj = subprocess.run(
        [str(rsysdsl_bin), "review", "--files", str(sysml_path), "--stdlib", "--format", "json"],
        capture_output=True,
        text=True,
    )
    pm = subprocess.run(
        [str(rsysdsl_bin), "review", "--files", str(sysml_path), "--stdlib", "--format", "markdown"],
        capture_output=True,
        text=True,
    )
    return json.loads(pj.stdout), pm.stdout


def call_openai_compat(
    base_url: str,
    api_key: str,
    model: str,
    system_prompt: str,
    user_prompt: str,
    timeout: int = 300,
    extra_body: dict | None = None,
) -> tuple[str, float]:
    url = base_url.rstrip("/") + "/chat/completions"
    payload: dict = {
        "model": model,
        "temperature": 0.0,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_prompt},
        ],
    }
    if extra_body:
        payload.update(extra_body)
    data = json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        body = json.loads(resp.read().decode("utf-8"))
    elapsed = time.monotonic() - t0
    msg = body["choices"][0]["message"]
    content = (msg.get("content") or "").strip()
    return content, elapsed


def extract_json_object(text: str) -> dict | None:
    text = text.strip()
    # Strip markdown code fences if present
    m = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", text, re.DOTALL)
    if m:
        text = m.group(1)
    else:
        start = text.find("{")
        end = text.rfind("}")
        if start != -1 and end > start:
            text = text[start : end + 1]
    try:
        obj = json.loads(text)
        return obj if isinstance(obj, dict) else None
    except Exception:
        return None


def extract_sysml_identifiers(sysml_text: str) -> set[str]:
    ids = set()
    for m in re.finditer(
        r"\b(?:package|part\s+def|part|port\s+def|port|interface\s+def|interface|item\s+def|item|requirement\s+def|requirement|action\s+def|action|state\s+def|state|calc\s+def|attribute|connection\s+def|enum\s+def)\s+([A-Za-z_][A-Za-z0-9_]*)",
        sysml_text,
    ):
        ids.add(m.group(1))
    return ids


def score_response(mode: str, gt_review: dict, sysml_text: str, parsed: dict | None) -> dict:
    gt_verdict = gt_review["summary"]["verdict"]
    gt_findings = gt_review.get("findings", [])
    # Priority findings: errors + warnings; if none, all infos
    critical = [f for f in gt_findings if f["severity"] in ("error", "warning")]
    if not critical:
        critical = gt_findings

    valid_handles = {f["id"] for f in gt_findings}
    valid_elements = extract_sysml_identifiers(sysml_text)
    for f in gt_findings:
        if f.get("element"):
            valid_elements.add(f["element"])
        if f.get("package"):
            valid_elements.add(f["package"])
    for pkg in gt_review.get("atlas", []):
        valid_elements.add(pkg["package"])

    if not parsed:
        return {
            "json_ok": False,
            "verdict_match": False,
            "pred_verdict": None,
            "gt_verdict": gt_verdict,
            "precision": 0.0,
            "recall": 0.0,
            "f1": 0.0,
            "hallucinated_handles": 0,
            "hallucinated_elements": 0,
            "cited_count": 0,
            "fix_grounded_rate": 0.0,
        }

    pred_verdict = str(parsed.get("verdict", "")).strip().upper()
    verdict_match = pred_verdict == gt_verdict

    top_issues = parsed.get("top_issues") or []
    if not isinstance(top_issues, list):
        top_issues = []

    cited_handles = []
    for h in parsed.get("cited_handles") or []:
        if isinstance(h, str) and h.strip():
            cited_handles.append(h.strip())
    for item in top_issues:
        if isinstance(item, dict) and item.get("handle"):
            h = str(item["handle"]).strip()
            if h not in cited_handles:
                cited_handles.append(h)

    if mode == "with_review":
        crit_handles = {f["id"] for f in critical}
        tp_all = sum(1 for h in cited_handles if h in valid_handles)
        tp_crit = sum(1 for h in cited_handles if h in crit_handles)
        halluc_handles = sum(1 for h in cited_handles if h not in valid_handles)
        precision = tp_all / len(cited_handles) if cited_handles else (1.0 if not gt_findings else 0.0)
        recall_denom = min(len(crit_handles), 5) if crit_handles else 0
        recall = min(1.0, tp_crit / recall_denom) if recall_denom else 1.0
        f1 = (2 * precision * recall / (precision + recall)) if (precision + recall) > 0 else 0.0

        halluc_elems = 0
        grounded_fixes = 0
        f_by_handle = {f["id"]: f for f in gt_findings}
        for item in top_issues:
            if not isinstance(item, dict):
                continue
            elem = str(item.get("element", "")).strip()
            if elem and elem not in valid_elements and not any(
                elem in ve or ve in elem for ve in valid_elements
            ):
                halluc_elems += 1
            h = str(item.get("handle", "")).strip()
            fix = str(item.get("fix", "")).strip().lower()
            if h in f_by_handle and fix:
                gt_fix = (f_by_handle[h].get("fix") or "").lower()
                gt_code = (f_by_handle[h].get("code") or "").lower()
                gt_tokens = {w for w in re.findall(r"[a-z0-9_]{4,}", gt_fix + " " + gt_code)}
                pred_tokens = {w for w in re.findall(r"[a-z0-9_]{4,}", fix)}
                if gt_tokens & pred_tokens:
                    grounded_fixes += 1
        fix_grounded_rate = grounded_fixes / len(top_issues) if top_issues else (1.0 if not gt_findings else 0.0)
        return {
            "json_ok": True,
            "verdict_match": verdict_match,
            "pred_verdict": pred_verdict,
            "gt_verdict": gt_verdict,
            "precision": round(precision, 3),
            "recall": round(recall, 3),
            "f1": round(f1, 3),
            "hallucinated_handles": halluc_handles,
            "hallucinated_elements": halluc_elems,
            "cited_count": len(cited_handles),
            "fix_grounded_rate": round(fix_grounded_rate, 3),
        }
    else:
        # raw_sysml mode: match reported issues against ground-truth critical elements/codes
        crit_elems = {f["element"].lower() for f in critical if f.get("element")}
        crit_codes = {f["code"].lower() for f in critical}
        valid_elems_lc = {e.lower() for e in valid_elements}
        matched = 0
        halluc_elems = 0
        for item in top_issues:
            if not isinstance(item, dict):
                continue
            elem = str(item.get("element", "")).strip().lower()
            code = str(item.get("code", "")).strip().lower()
            fix = str(item.get("fix", "")).strip().lower()
            if elem and elem not in valid_elems_lc and not any(
                elem in ve or ve in elem for ve in valid_elems_lc
            ):
                halluc_elems += 1
            if (elem and any(elem in ce or ce in elem for ce in crit_elems)) or (
                code and code in crit_codes
            ):
                matched += 1
        denom_p = len(top_issues)
        denom_r = min(len(critical), 5)
        precision = matched / denom_p if denom_p else (1.0 if not critical else 0.0)
        recall = min(1.0, matched / denom_r) if denom_r else 1.0
        f1 = (2 * precision * recall / (precision + recall)) if (precision + recall) > 0 else 0.0
        return {
            "json_ok": True,
            "verdict_match": verdict_match,
            "pred_verdict": pred_verdict,
            "gt_verdict": gt_verdict,
            "precision": round(precision, 3),
            "recall": round(recall, 3),
            "f1": round(f1, 3),
            "hallucinated_handles": 0,
            "hallucinated_elements": halluc_elems,
            "cited_count": len(top_issues),
            "fix_grounded_rate": round(precision, 3),
        }


def build_prompts(mode: str, skill_text: str, sysml_text: str, review_md: str) -> tuple[str, str]:
    schema_instr = (
        "Return ONLY a single valid JSON object (no prose outside JSON) with keys:\n"
        '  "verdict": "PASS" | "NEEDS_FIXES" | "FAIL",\n'
        '  "cited_handles": ["F1", ...] (up to 5 highest-priority handles from the dossier; empty list if none),\n'
        '  "top_issues": [{"handle": "F1", "code": "<rule_code>", "element": "<exact_element>", "fix": "<1-line fix>"}] (up to 5),\n'
        '  "summary": "<1-2 sentence engineering assessment>"'
    )
    if mode == "with_review":
        sys_p = f"{skill_text}\n\n{schema_instr}"
        usr_p = f"Evaluate this SysML v2 model using ONLY the following `rsysdsl review` dossier:\n\n{review_md}"
    else:
        sys_p = (
            "You are a SysML v2 model reviewer. Inspect the raw SysML v2 model and report "
            "validation errors, orphan requirements, unused definitions, unperformed actions, "
            "unconnected ports, or duplicate parts. Verdict is FAIL if errors exist, "
            "NEEDS_FIXES if warnings exist, else PASS.\n\n"
            + schema_instr
        )
        usr_p = f"Evaluate this raw SysML v2 model:\n\n```sysml\n{sysml_text}\n```"
    return sys_p, usr_p


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus-dir", type=Path, default=DEFAULT_CORPUS_DIR)
    parser.add_argument("--bin", type=Path, default=DEFAULT_BIN)
    parser.add_argument("--provider", choices=["ollama", "gemini"], required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--mode", choices=["with_review", "raw_sysml", "both"], default="both")
    parser.add_argument("--only", help="Comma-separated list of model ids to run")
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--json-out", type=Path, required=True)
    args = parser.parse_args()

    if args.provider == "ollama":
        base_url = os.environ.get("OLLAMA_OPENAI_URL", "http://127.0.0.1:11434/v1")
        api_key = "ollama"
        extra_body = {
            "reasoning_effort": "none",
            "response_format": {"type": "json_object"},
        }
    else:
        base_url = "https://generativelanguage.googleapis.com/v1beta/openai/"
        api_key = os.environ.get("GEMINI_API_KEY", "")
        if not api_key:
            print("error: GEMINI_API_KEY is not set", file=sys.stderr)
            return 2
        extra_body = {}

    index_path = args.corpus_dir / "index.json"
    models = json.loads(index_path.read_text(encoding="utf-8"))
    for m in models:
        m["is_seeded"] = False
    models.extend(materialize_seeded_defects(args.corpus_dir))

    if args.only:
        want = {x.strip() for x in args.only.split(",") if x.strip()}
        models = [m for m in models if m["id"] in want]

    skill_text = EVAL_SKILL_PATH.read_text(encoding="utf-8")
    modes = ["raw_sysml", "with_review"] if args.mode == "both" else [args.mode]

    # Cache deterministic rsysdsl review outputs across modes
    review_cache: dict[str, tuple[dict, str]] = {}

    all_results = {
        "provider": args.provider,
        "model": args.model,
        "modes": {},
    }

    for mode in modes:
        print(f"\n=== Provider={args.provider} Model={args.model} Mode={mode} ({len(models)} models) ===", flush=True)
        rows = []
        for m in models:
            mid = m["id"]
            sysml_path = Path(m["path"])
            sysml_text = sysml_path.read_text(encoding="utf-8")
            if mid not in review_cache:
                review_cache[mid] = run_review(args.bin, sysml_path)
            gt_review, review_md = review_cache[mid]
            sys_p, usr_p = build_prompts(mode, skill_text, sysml_text, review_md)
            try:
                raw_resp, elapsed = call_openai_compat(
                    base_url, api_key, args.model, sys_p, usr_p, timeout=args.timeout, extra_body=extra_body
                )
                parsed = extract_json_object(raw_resp)
                err_msg = ""
            except Exception as exc:
                raw_resp, elapsed, parsed, err_msg = "", 0.0, None, str(exc)

            sc = score_response(mode, gt_review, sysml_text, parsed)
            sc["id"] = mid
            sc["is_seeded"] = m["is_seeded"]
            sc["elapsed_s"] = round(elapsed, 2)
            sc["error"] = err_msg
            rows.append(sc)
            vm = "OK" if sc["verdict_match"] else f"MISS({sc['pred_verdict']}!={sc['gt_verdict']})"
            print(
                f"  {mid:28s} {vm:22s} P={sc['precision']:.2f} R={sc['recall']:.2f} F1={sc['f1']:.2f} "
                f"halluc_h={sc['hallucinated_handles']} halluc_e={sc['hallucinated_elements']} {sc['elapsed_s']:5.1f}s",
                flush=True,
            )

        n = len(rows) or 1
        agg = {
            "count": len(rows),
            "json_ok_rate": round(sum(1 for r in rows if r["json_ok"]) / n, 3),
            "verdict_accuracy": round(sum(1 for r in rows if r["verdict_match"]) / n, 3),
            "avg_precision": round(sum(r["precision"] for r in rows) / n, 3),
            "avg_recall": round(sum(r["recall"] for r in rows) / n, 3),
            "avg_f1": round(sum(r["f1"] for r in rows) / n, 3),
            "total_hallucinated_handles": sum(r["hallucinated_handles"] for r in rows),
            "total_hallucinated_elements": sum(r["hallucinated_elements"] for r in rows),
            "avg_fix_grounded": round(sum(r["fix_grounded_rate"] for r in rows) / n, 3),
            "avg_latency_s": round(sum(r["elapsed_s"] for r in rows) / n, 2),
        }
        print(f"  AGGREGATE ({mode}): {json.dumps(agg)}", flush=True)
        all_results["modes"][mode] = {"aggregate": agg, "per_model": rows}

    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(all_results, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
