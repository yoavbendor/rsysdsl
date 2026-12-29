#!/usr/bin/env python3
"""Measure workspace-wide LLVM source-based code coverage for `crates/*` using `llvm-tools-preview`.

Usage:
    python3 scripts/workspace-coverage.py
    python3 scripts/workspace-coverage.py --fast --cold-files 30 --json /tmp/ws-cov.json
    python3 scripts/workspace-coverage.py -p sysml-analyze -p sysml-view --min-crate sysml-view=50
    python3 scripts/workspace-coverage.py --html target/llvm-cov-ws/html
"""

from __future__ import annotations

import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
import glob
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time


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


def workspace_crates(root: Path, includes: list[str], excludes: list[str]) -> tuple[dict[str, dict], list[str], Path]:
    cmd = ["cargo", "metadata", "--no-deps", "--format-version=1"]
    data = json.loads(subprocess.check_output(cmd, cwd=root, text=True))
    crates_dir = (root / "crates").resolve()
    by_id: dict[str, dict] = {}
    selected: list[str] = []
    inc_set = set(includes)
    exc_set = set(excludes)

    for pkg in data["packages"]:
        by_id[pkg["id"]] = pkg
        manifest_dir = Path(pkg["manifest_path"]).resolve().parent
        if manifest_dir.parent != crates_dir:
            continue
        name = pkg["name"]
        if inc_set and name not in inc_set:
            continue
        if name in exc_set:
            continue
        selected.append(name)

    if inc_set:
        found = set(selected)
        missing = sorted(inc_set - found)
        if missing:
            sys.exit(f"error: unknown crate(s) under crates/: {', '.join(missing)}")
    selected.sort()
    if not selected:
        sys.exit("error: no crates selected")
    return by_id, selected, Path(data["target_directory"])


def compiler_info() -> tuple[Path, str]:
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    libdir = subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()
    return sysroot, libdir


def collect_test_binaries(
    root: Path,
    crates: list[str],
    build_env: dict[str, str],
    target_dir: Path,
) -> list[dict]:
    cmd = ["cargo", "test", "--no-run", "--message-format=json-render-diagnostics", "--target-dir", str(target_dir)]
    for crate in crates:
        cmd.extend(["-p", crate])
    proc = subprocess.run(cmd, cwd=root, env=build_env, stdout=subprocess.PIPE, text=True)
    if proc.returncode != 0:
        sys.exit(proc.returncode)

    seen: set[str] = set()
    artifacts: list[dict] = []
    for line in proc.stdout.splitlines():
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        exe = msg.get("executable")
        if exe and msg.get("profile", {}).get("test") and exe not in seen and Path(exe).exists():
            seen.add(exe)
            artifacts.append(msg)
    if not artifacts:
        sys.exit("error: no compiled test binaries found")
    return artifacts


def filter_artifacts(artifacts: list[dict], fast: bool, skip_trybuild: bool) -> list[dict]:
    kept: list[dict] = []
    for art in artifacts:
        stem = Path(art["target"]["src_path"]).stem
        if fast and stem in {"agreement", "damaged_input"}:
            print(f"[coverage] skip (--fast): {art['target']['name']}", flush=True)
            continue
        if skip_trybuild and stem in {"gate1_compile_safety", "typed_network"}:
            print(f"[coverage] skip (--skip-trybuild): {art['target']['name']}", flush=True)
            continue
        kept.append(art)
    return kept


def test_env(pkg: dict, target_dir: Path, tools: tuple[Path, str], prof_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    # Keep subprocess cargo/rustc calls inside tests from compiling throwaway crates with coverage flags.
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    paths = [str(target_dir / "debug" / "deps"), tools[1], env.get("LD_LIBRARY_PATH", "")]
    toolchain_bin = str(tools[0] / "bin")
    env.update(
        {
            "CARGO": str(tools[0] / "bin" / "cargo"),
            "RUSTC": str(tools[0] / "bin" / "rustc"),
            "PATH": f"{toolchain_bin}:{env.get('PATH', '')}",
            "CARGO_MANIFEST_DIR": str(Path(pkg["manifest_path"]).parent),
            "CARGO_PKG_NAME": pkg["name"],
            "CARGO_PKG_VERSION": pkg["version"],
            "LD_LIBRARY_PATH": ":".join(p for p in paths if p),
            "LLVM_PROFILE_FILE": str(prof_dir / "ws-%p-%m.profraw"),
        }
    )
    env.setdefault("DAMAGE_SECONDS", "2")
    return env


def run_one(
    art: dict,
    pkg: dict,
    target_dir: Path,
    tools: tuple[Path, str],
    prof_dir: Path,
) -> dict:
    manifest_dir = Path(pkg["manifest_path"]).parent
    rel_src = Path(art["target"]["src_path"]).relative_to(manifest_dir)
    name = f"{pkg['name']} {rel_src}"
    start = time.monotonic()
    done = subprocess.run(
        [art["executable"]],
        cwd=manifest_dir,
        env=test_env(pkg, target_dir, tools, prof_dir),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
    )
    elapsed = time.monotonic() - start
    totals = re.search(r"^test result: .*?(\d+) passed; (\d+) failed; (\d+) ignored", done.stdout, re.M)
    passed = int(totals[1]) if totals else 0
    ok = done.returncode == 0 and totals is not None
    print(f"{'ok    ' if ok else 'FAILED'} {elapsed:6.1f} s {passed:4} tests  {name}", flush=True)
    return {"name": name, "ok": ok, "seconds": elapsed, "passed": passed, "code": done.returncode, "text": done.stdout}


def parse_min_crates(specs: list[str]) -> list[tuple[str, float]]:
    parsed: list[tuple[str, float]] = []
    for item in specs:
        if "=" not in item:
            sys.exit(f"error: --min-crate must be CRATE=PCT, got `{item}`")
        name, val = item.split("=", 1)
        try:
            pct = float(val)
        except ValueError:
            sys.exit(f"error: invalid percentage in --min-crate `{item}`")
        parsed.append((name.strip(), pct))
    return parsed


def aggregate_by_crate(files: list[dict], root: Path) -> tuple[list[tuple], list[tuple]]:
    crate_stats: dict[str, dict[str, int]] = defaultdict(
        lambda: {"lc": 0, "lt": 0, "fc": 0, "ft": 0, "rc": 0, "rt": 0}
    )
    file_rows: list[tuple] = []

    for entry in files:
        rel = os.path.relpath(entry["filename"], root)
        parts = Path(rel).parts
        if len(parts) < 3 or parts[0] != "crates" or parts[2] != "src":
            continue
        crate = parts[1]
        s = entry["summary"]
        lc, lt = s["lines"]["covered"], s["lines"]["count"]
        fc, ft = s["functions"]["covered"], s["functions"]["count"]
        rc, rt = s["regions"]["covered"], s["regions"]["count"]
        lp = s["lines"]["percent"]

        agg = crate_stats[crate]
        agg["lc"] += lc
        agg["lt"] += lt
        agg["fc"] += fc
        agg["ft"] += ft
        agg["rc"] += rc
        agg["rt"] += rt
        file_rows.append((rel, lc, lt, lp, fc, ft, s["functions"]["percent"], s["regions"]["percent"]))

    crate_rows: list[tuple] = []
    for crate, agg in crate_stats.items():
        lp = (100.0 * agg["lc"] / agg["lt"]) if agg["lt"] else 0.0
        fp = (100.0 * agg["fc"] / agg["ft"]) if agg["ft"] else 0.0
        rp = (100.0 * agg["rc"] / agg["rt"]) if agg["rt"] else 0.0
        crate_rows.append((crate, agg["lc"], agg["lt"], lp, agg["fc"], agg["ft"], fp, agg["rc"], agg["rt"], rp))

    crate_rows.sort(key=lambda r: (r[3], r[0]))
    return crate_rows, file_rows


def print_report(
    crate_rows: list[tuple],
    file_rows: list[tuple],
    cold_files: int,
) -> dict[str, float]:
    print()
    print(f"{'Crate':<24} {'Lines':>13} {'Line%':>7} {'Fns':>9} {'Fn%':>7} {'Reg%':>7}")
    print("-" * 72)
    tot_lc = tot_lt = tot_fc = tot_ft = tot_rc = tot_rt = 0
    by_crate: dict[str, float] = {}
    for crate, lc, lt, lp, fc, ft, fp, rc, rt, rp in crate_rows:
        tot_lc += lc
        tot_lt += lt
        tot_fc += fc
        tot_ft += ft
        tot_rc += rc
        tot_rt += rt
        by_crate[crate] = lp
        print(f"{crate:<24} {lc:>6}/{lt:<6} {lp:>6.1f}% {fc:>4}/{ft:<4} {fp:>6.1f}% {rp:>6.1f}%")
    print("-" * 72)
    tlp = (100.0 * tot_lc / tot_lt) if tot_lt else 0.0
    tfp = (100.0 * tot_fc / tot_ft) if tot_ft else 0.0
    trp = (100.0 * tot_rc / tot_rt) if tot_rt else 0.0
    print(f"{'TOTAL':<24} {tot_lc:>6}/{tot_lt:<6} {tlp:>6.1f}% {tot_fc:>4}/{tot_ft:<4} {tfp:>6.1f}% {trp:>6.1f}%")

    if cold_files > 0 and file_rows:
        print()
        print(f"Coldest {min(cold_files, len(file_rows))} files by line coverage:")
        for rel, lc, lt, lp, *_ in sorted(file_rows, key=lambda r: (r[3], -(r[2] - r[1])))[:cold_files]:
            print(f"  {lp:5.1f}%  {lt - lc:4d}/{lt:<4} missed  {rel}")
    return by_crate


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Measure workspace-wide LLVM coverage for crates/*")
    parser.add_argument("-p", "--package", action="append", default=[], help="Crate under crates/ to include (repeatable)")
    parser.add_argument("--exclude", action="append", default=[], help="Crate under crates/ to exclude (repeatable)")
    parser.add_argument("--cold-files", type=int, default=25, help="Number of lowest-coverage files to show (default: 25)")
    parser.add_argument("--min-crate", action="append", default=[], help="Require CRATE=PCT line coverage (repeatable)")
    parser.add_argument("--json", type=Path, default=None, help="Optional path to write summary JSON")
    parser.add_argument("--html", type=Path, default=None, help="Optional directory to write HTML report")
    parser.add_argument("--skip-trybuild", action="store_true", help="Skip trybuild test runners")
    parser.add_argument("--fast", action="store_true", help="Skip slow randomized runners (agreement, damaged_input)")
    parser.add_argument("--jobs", type=int, default=None, help="Max parallel test binaries (default: CPU count)")
    return parser


def main() -> int:
    args = build_arg_parser().parse_args()
    min_crates = parse_min_crates(args.min_crate)

    root = repo_root()
    llvm_profdata = find_llvm_tool("llvm-profdata")
    llvm_cov = find_llvm_tool("llvm-cov")
    by_id, crates, _ = workspace_crates(root, args.package, args.exclude)
    tools = compiler_info()

    cov_dir = root / "target" / "llvm-cov-ws"
    prof_dir = cov_dir / "profraw"
    build_prof_dir = cov_dir / "build-profraw"
    target_dir = cov_dir / "target"
    if prof_dir.exists():
        shutil.rmtree(prof_dir)
    if build_prof_dir.exists():
        shutil.rmtree(build_prof_dir)
    prof_dir.mkdir(parents=True, exist_ok=True)
    build_prof_dir.mkdir(parents=True, exist_ok=True)

    build_env = os.environ.copy()
    existing_flags = build_env.get("RUSTFLAGS", "").strip()
    build_env["RUSTFLAGS"] = (existing_flags + " -C instrument-coverage").strip()
    build_env["CARGO_PROFILE_DEV_DEBUG"] = "0"
    build_env["CARGO_INCREMENTAL"] = "0"
    build_env["LLVM_PROFILE_FILE"] = str(build_prof_dir / "build-%p-%m.profraw")

    print(f"[coverage] building instrumented test binaries for {len(crates)} crates...", flush=True)
    artifacts = collect_test_binaries(root, crates, build_env, target_dir)
    to_run = filter_artifacts(artifacts, args.fast, args.skip_trybuild)
    if not to_run:
        sys.exit("error: no test binaries left after filters")

    jobs = args.jobs or os.cpu_count() or 1
    print(f"[coverage] running {len(to_run)} test binaries with {jobs} worker(s)...", flush=True)
    start = time.monotonic()
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        results = list(pool.map(lambda a: run_one(a, by_id[a["package_id"]], target_dir, tools, prof_dir), to_run))
    elapsed = time.monotonic() - start
    failed = [r for r in results if not r["ok"]]
    for res in failed:
        print(f"\n===== {res['name']} (exit {res['code']})\n{res['text']}", flush=True)
    print(
        f"\n[coverage] {len(results)} binaries, {sum(r['passed'] for r in results)} tests passed, "
        f"{len(failed)} failed in {elapsed:.1f} s",
        flush=True,
    )
    if failed:
        return 1

    profraws = sorted(prof_dir.glob("*.profraw"))
    if not profraws:
        sys.exit(f"error: no .profraw files produced in {prof_dir}")

    profdata = cov_dir / "workspace.profdata"
    subprocess.run(
        [str(llvm_profdata), "merge", "-sparse", *[str(p) for p in profraws], "-o", str(profdata)],
        check=True,
    )

    bins = [Path(a["executable"]) for a in to_run]
    object_args: list[str] = [str(bins[0])]
    for b in bins[1:]:
        object_args.extend(["-object", str(b)])
    src_dirs = [str((root / "crates" / c / "src").resolve()) for c in crates if (root / "crates" / c / "src").is_dir()]

    export_cmd = [
        str(llvm_cov),
        "export",
        "--summary-only",
        f"--instr-profile={profdata}",
        *object_args,
        *src_dirs,
    ]
    data = json.loads(subprocess.check_output(export_cmd, text=True))

    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(data, indent=2) + "\n")

    crate_rows, file_rows = aggregate_by_crate(data["data"][0]["files"], root)
    by_crate = print_report(crate_rows, file_rows, args.cold_files)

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
            *src_dirs,
        ]
        subprocess.run(show_cmd, check=True)
        print(f"\n[coverage] HTML report written to {args.html}/index.html")

    below: list[str] = []
    for name, threshold in min_crates:
        if name not in by_crate:
            below.append(f"{name}: missing from report (threshold {threshold:.2f}%)")
        elif by_crate[name] < threshold:
            below.append(f"{name}: {by_crate[name]:.2f}% < {threshold:.2f}%")
    if below:
        print("\nerror: coverage thresholds not met:\n  " + "\n  ".join(below), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
