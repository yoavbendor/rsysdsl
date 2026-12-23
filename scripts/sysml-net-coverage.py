#!/usr/bin/env python3
"""Measure LLVM source-based code coverage for `sysml-net` using rustup's `llvm-tools-preview`.

Usage:
    python3 scripts/sysml-net-coverage.py
    python3 scripts/sysml-net-coverage.py --min-line-coverage 70
    python3 scripts/sysml-net-coverage.py --html target/llvm-cov/html --json target/llvm-cov/summary.json
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def find_llvm_tool(name: str) -> Path:
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    matches = glob.glob(os.path.join(sysroot, "lib", "rustlib", "*", "bin", name))
    if not matches:
        sys.exit(
            f"error: `{name}` not found under {sysroot}. "
            "Install it with: rustup component add llvm-tools-preview"
        )
    return Path(matches[0])


def collect_test_binaries(root: Path, env: dict[str, str], target_dir: Path) -> list[Path]:
    cmd = [
        "cargo",
        "test",
        "-p",
        "sysml-net",
        "--no-run",
        "--message-format=json",
        "--target-dir",
        str(target_dir),
    ]
    proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True)
    if proc.returncode != 0:
        sys.stderr.write(proc.stderr)
        sys.exit(proc.returncode)
    bins: list[Path] = []
    for line in proc.stdout.splitlines():
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact":
            exe = msg.get("executable")
            pkg = msg.get("package_id", "")
            if exe and "sysml-net" in pkg and Path(exe).exists():
                bins.append(Path(exe))
    if not bins:
        sys.exit("error: no compiled sysml-net test binaries found")
    return sorted(set(bins))


def main() -> None:
    parser = argparse.ArgumentParser(description="Measure sysml-net LLVM coverage")
    parser.add_argument(
        "--min-line-coverage",
        type=float,
        default=None,
        help="Fail with exit code 1 if total sysml-net line coverage is below this percentage",
    )
    parser.add_argument(
        "--html",
        type=Path,
        default=None,
        help="Optional directory to write an HTML coverage report via `llvm-cov show`",
    )
    parser.add_argument(
        "--json",
        type=Path,
        default=None,
        help="Optional path to write the `llvm-cov export --summary-only` JSON",
    )
    parser.add_argument(
        "--cold-files",
        type=int,
        default=10,
        help="Number of lowest-line-coverage files to highlight (default: 10)",
    )
    args = parser.parse_args()

    root = repo_root()
    llvm_profdata = find_llvm_tool("llvm-profdata")
    llvm_cov = find_llvm_tool("llvm-cov")

    cov_dir = root / "target" / "llvm-cov"
    prof_dir = cov_dir / "profraw"
    target_dir = cov_dir / "target"
    if prof_dir.exists():
        shutil.rmtree(prof_dir)
    prof_dir.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    existing_flags = env.get("RUSTFLAGS", "").strip()
    env["RUSTFLAGS"] = (existing_flags + " -C instrument-coverage").strip()
    env["LLVM_PROFILE_FILE"] = str(prof_dir / "sysml-net-%p-%m.profraw")

    print("[coverage] building instrumented sysml-net test binaries...", flush=True)
    bins = collect_test_binaries(root, env, target_dir)

    print(f"[coverage] running sysml-net tests ({len(bins)} test binaries)...", flush=True)
    run_cmd = [
        "cargo",
        "test",
        "-p",
        "sysml-net",
        "--lib",
        "--tests",
        "--target-dir",
        str(target_dir),
    ]
    proc = subprocess.run(run_cmd, cwd=root, env=env)
    if proc.returncode != 0:
        sys.exit(proc.returncode)

    profraws = sorted(prof_dir.glob("*.profraw"))
    if not profraws:
        sys.exit(f"error: no .profraw files produced in {prof_dir}")

    profdata = cov_dir / "sysml-net.profdata"
    subprocess.run(
        [str(llvm_profdata), "merge", "-sparse", *[str(p) for p in profraws], "-o", str(profdata)],
        check=True,
    )

    src_prefix = str((root / "crates" / "sysml-net" / "src").resolve())
    object_args: list[str] = [str(bins[0])]
    for b in bins[1:]:
        object_args.extend(["-object", str(b)])

    export_cmd = [
        str(llvm_cov),
        "export",
        "--summary-only",
        f"--instr-profile={profdata}",
        *object_args,
        src_prefix,
    ]
    export_json = subprocess.check_output(export_cmd, text=True)
    data = json.loads(export_json)

    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(data, indent=2) + "\n")

    files = data["data"][0]["files"]
    rows = []
    for f in files:
        rel = os.path.relpath(f["filename"], root)
        s = f["summary"]
        rows.append(
            (
                rel,
                s["lines"]["covered"],
                s["lines"]["count"],
                s["lines"]["percent"],
                s["functions"]["covered"],
                s["functions"]["count"],
                s["functions"]["percent"],
                s["regions"]["percent"],
            )
        )
    rows.sort(key=lambda r: r[0])

    totals = data["data"][0]["totals"]
    line_pct = totals["lines"]["percent"]
    fn_pct = totals["functions"]["percent"]
    reg_pct = totals["regions"]["percent"]

    print()
    print(f"{'File':<46} {'Lines':>13} {'Line%':>7} {'Fns':>9} {'Fn%':>7} {'Reg%':>7}")
    print("-" * 94)
    for rel, lc, lt, lp, fc, ft, fp, rp in rows:
        print(f"{rel:<46} {lc:>6}/{lt:<6} {lp:>6.1f}% {fc:>4}/{ft:<4} {fp:>6.1f}% {rp:>6.1f}%")
    print("-" * 94)
    print(
        f"{'TOTAL':<46} "
        f"{totals['lines']['covered']:>6}/{totals['lines']['count']:<6} {line_pct:>6.1f}% "
        f"{totals['functions']['covered']:>4}/{totals['functions']['count']:<4} {fn_pct:>6.1f}% "
        f"{reg_pct:>6.1f}%"
    )

    if args.cold_files > 0:
        print()
        print(f"Coldest {min(args.cold_files, len(rows))} files by line coverage:")
        for rel, lc, lt, lp, *_ in sorted(rows, key=lambda r: r[3])[: args.cold_files]:
            missed = lt - lc
            print(f"  {lp:5.1f}%  {rel} ({missed} uncovered lines of {lt})")

    if args.html:
        args.html.mkdir(parents=True, exist_ok=True)
        show_cmd = [
            str(llvm_cov),
            "show",
            "--format=html",
            f"--output-dir={args.html}",
            f"--instr-profile={profdata}",
            "--show-line-counts-or-regions",
            *object_args,
            src_prefix,
        ]
        subprocess.run(show_cmd, check=True)
        print(f"\n[coverage] HTML report written to {args.html}/index.html")

    if args.min_line_coverage is not None and line_pct < args.min_line_coverage:
        sys.exit(
            f"error: sysml-net line coverage {line_pct:.2f}% is below "
            f"threshold {args.min_line_coverage:.2f}%"
        )


if __name__ == "__main__":
    main()
