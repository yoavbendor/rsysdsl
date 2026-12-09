#!/usr/bin/env python3
"""Run Tier 1 (roundtrip-check) and Tier 2 (lift -> cargo run -> validate) on the eval corpus."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CORPUS_DIR = Path("/tmp/sysml_eval_corpus")
DEFAULT_BIN = REPO_ROOT / "target" / "debug" / "rsysdsl"


def ensure_tier2_crate(crate_dir: Path) -> None:
    src_dir = crate_dir / "src"
    src_dir.mkdir(parents=True, exist_ok=True)
    cargo_toml = crate_dir / "Cargo.toml"
    content = f"""[workspace]

[package]
name = "eval-tier2-runner"
version = "0.1.0"
edition = "2021"

[dependencies]
sysml-dsl = {{ path = "{REPO_ROOT / 'crates' / 'sysml-dsl'}" }}
sysml-std = {{ path = "{REPO_ROOT / 'crates' / 'sysml-std'}" }}
sysml-emit = {{ path = "{REPO_ROOT / 'crates' / 'sysml-emit'}" }}
sysml-ir = {{ path = "{REPO_ROOT / 'crates' / 'sysml-ir'}" }}
"""
    if not cargo_toml.exists() or cargo_toml.read_text(encoding="utf-8") != content:
        cargo_toml.write_text(content, encoding="utf-8")


def run_tier1(rsysdsl_bin: Path, sysml_path: Path, reemitted_path: Path) -> dict:
    t0 = time.monotonic()
    proc = subprocess.run(
        [
            str(rsysdsl_bin),
            "roundtrip-check",
            str(sysml_path),
            "--reemitted-out",
            str(reemitted_path),
        ],
        capture_output=True,
        text=True,
    )
    elapsed_ms = int((time.monotonic() - t0) * 1000)
    parsed = None
    try:
        parsed = json.loads(proc.stdout)
    except Exception:
        pass
    return {
        "ok": proc.returncode == 0 and bool(parsed and parsed.get("ok", False)),
        "exit_code": proc.returncode,
        "elapsed_ms": elapsed_ms,
        "report": parsed,
        "stderr": proc.stderr.strip()[:500],
    }


def run_tier2(rsysdsl_bin: Path, sysml_path: Path, crate_dir: Path, emitted_out: Path) -> dict:
    t0 = time.monotonic()
    main_rs = crate_dir / "src" / "main.rs"
    # Step 1: lift -> main.rs
    lift_proc = subprocess.run(
        [str(rsysdsl_bin), "lift", str(sysml_path), "--emit-main", "-o", str(main_rs)],
        capture_output=True,
        text=True,
    )
    if lift_proc.returncode != 0:
        return {
            "ok": False,
            "stage": "lift",
            "elapsed_ms": int((time.monotonic() - t0) * 1000),
            "error": (lift_proc.stderr or lift_proc.stdout).strip()[:800],
        }
    # Constructs the generated Rust drops (comments only): the pass is lossy when N > 0.
    try:
        lossy = int(json.loads(lift_proc.stdout)["stats"]["rust_dropped_count"])
    except Exception:
        lossy = None

    # Step 2: cargo run (compile + emit .sysml)
    cargo_proc = subprocess.run(
        ["cargo", "run", "-q", "--manifest-path", str(crate_dir / "Cargo.toml")],
        capture_output=True,
        text=True,
    )
    if cargo_proc.returncode != 0:
        # Extract concise error lines from rustc
        err_lines = [
            line
            for line in cargo_proc.stderr.splitlines()
            if line.startswith("error") or "-->" in line or "^" in line
        ]
        summary = "\n".join(err_lines[:20]) or cargo_proc.stderr.strip()[:800]
        return {
            "ok": False,
            "stage": "rustc",
            "lossy": lossy,
            "elapsed_ms": int((time.monotonic() - t0) * 1000),
            "error": summary,
        }

    emitted_out.write_text(cargo_proc.stdout, encoding="utf-8")

    # Step 3: validate emitted .sysml with stdlib
    val_proc = subprocess.run(
        [str(rsysdsl_bin), "validate", str(emitted_out), "--stdlib"],
        capture_output=True,
        text=True,
    )
    val_json = None
    try:
        val_json = json.loads(val_proc.stdout)
    except Exception:
        pass
    val_ok = val_proc.returncode == 0
    t2_facts = None
    if emitted_out.exists():
        rt_proc = subprocess.run(
            [str(rsysdsl_bin), "roundtrip-check", str(emitted_out)],
            capture_output=True,
            text=True,
        )
        try:
            t2_facts = json.loads(rt_proc.stdout)["roundtrip"]["total_original_facts"]
        except Exception:
            pass
    return {
        "ok": val_ok,
        "stage": "ok" if val_ok else "validate",
        "lossy": lossy,
        "elapsed_ms": int((time.monotonic() - t0) * 1000),
        "validate_errors": (val_json or {}).get("error_count") if isinstance(val_json, dict) else None,
        "validate_warnings": (val_json or {}).get("warning_count") if isinstance(val_json, dict) else None,
        "t2_facts": t2_facts,
        "error": "" if val_ok else (val_proc.stdout or val_proc.stderr).strip()[:600],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus-dir", type=Path, default=DEFAULT_CORPUS_DIR)
    parser.add_argument("--bin", type=Path, default=DEFAULT_BIN)
    parser.add_argument("--skip-tier2", action="store_true")
    parser.add_argument("--only", help="Run only one model id")
    parser.add_argument("--json-out", type=Path)
    args = parser.parse_args()

    index_path = args.corpus_dir / "index.json"
    if not index_path.exists():
        print(f"Missing {index_path}. Run fetch_sysml_corpus.py first.", file=sys.stderr)
        return 1

    models = json.loads(index_path.read_text(encoding="utf-8"))
    if args.only:
        models = [m for m in models if m["id"] == args.only]

    reemit_dir = args.corpus_dir / "reemitted"
    reemit_dir.mkdir(parents=True, exist_ok=True)
    tier2_crate = args.corpus_dir / "tier2_crate"
    tier2_emit_dir = args.corpus_dir / "tier2_emitted"
    tier2_emit_dir.mkdir(parents=True, exist_ok=True)
    if not args.skip_tier2:
        ensure_tier2_crate(tier2_crate)

    results = []
    t1_fidelity_pass = 0
    t1_lossless = 0
    t1_valid_pass = 0
    t2_pass = 0
    t2_lossy = 0
    for m in models:
        mid = m["id"]
        sysml_path = Path(m["path"])
        t1 = run_tier1(args.bin, sysml_path, reemit_dir / f"{mid}.sysml")
        rep = t1.get("report") or {}
        rt = rep.get("roundtrip") or {}
        fid_ok = bool(rt.get("fidelity_ok", False))
        lossless = bool(rt.get("lossless", False))
        if lossless:
            t1_lossless += 1
        val_ok = bool(rep.get("validation_ok", False))
        orig_facts = int(rt.get("total_original_facts") or 0)
        if fid_ok:
            t1_fidelity_pass += 1
        if t1["ok"]:
            t1_valid_pass += 1
        t2 = None
        if not args.skip_tier2:
            t2 = run_tier2(args.bin, sysml_path, tier2_crate, tier2_emit_dir / f"{mid}.sysml")
            if t2["ok"]:
                t2_pass += 1
                if t2.get("lossy"):
                    t2_lossy += 1

        t1_s = "PASS" if t1["ok"] else ("FID_OK(upst_val)" if fid_ok and not val_ok else f"FAIL(rc={t1['exit_code']})")
        if fid_ok and not lossless:
            # Facts match, but the lifter logged constructs it could not carry (lost on both sides).
            t1_s += f"/LOSSY({rt.get('original_unsupported_count', '?')})"
        if t2 is None:
            t2_s = "SKIP"
        elif not t2["ok"]:
            t2_s = f"FAIL({t2['stage']})"
        elif t2.get("lossy"):
            t2_s = f"PASS(lossy:{t2['lossy']})"
        else:
            t2_s = "PASS"
        ret_s = ""
        if t2 and t2.get("t2_facts") is not None and orig_facts > 0:
            ret_s = f"  facts={t2['t2_facts']:3d}/{orig_facts:<3d} ({100.0 * t2['t2_facts'] / orig_facts:5.1f}%)"
        print(f"{mid:24s}  T1={t1_s:16s}  T2={t2_s:14s}{ret_s}")
        if not fid_ok:
            msg = rt or t1.get("stderr")
            print(f"   T1 detail: {str(msg)[:240]}")
        if t2 and not t2["ok"]:
            first_lines = " | ".join(t2.get("error", "").splitlines()[:3])
            print(f"   T2 detail: {first_lines[:240]}")

        results.append({"id": mid, "tier1": t1, "tier2": t2})

    print(
        f"\nSummary: Tier 1 fidelity = {t1_fidelity_pass}/{len(results)}, "
        f"Tier 1 lossless = {t1_lossless}/{len(results)}, "
        f"Tier 1 valid = {t1_valid_pass}/{len(results)}, "
        f"Tier 2 = {t2_pass}/{len(results)} (lossy passes: {t2_lossy})"
    )
    if args.json_out:
        args.json_out.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
