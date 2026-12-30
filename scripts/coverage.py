#!/usr/bin/env python3
"""Which lines of `crates/*` do the tests run? Per crate, and the files with the fewest.

    scripts/coverage.py                                   all crates
    scripts/coverage.py -p sysml-net --min sysml-net=93   one crate; fails below 93 % of its lines (CI)
    scripts/coverage.py -p sysml-view --html target/llvm-cov/html

A crate is measured with the tests of the crates named by `-p` only. Builds and runs the tests as
`test-side-by-side.py` does. Needs `rustup component add llvm-tools-preview`.
"""

import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "target/llvm-cov"


def side_by_side():
    spec = importlib.util.spec_from_file_location("side_by_side", ROOT / "scripts/test-side-by-side.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def llvm_tool(sysroot: Path, name: str) -> Path:
    found = next(sysroot.glob(f"lib/rustlib/*/bin/{name}"), None)
    return found or sys.exit(f"error: no `{name}`: rustup component add llvm-tools-preview")


def least(text: str) -> tuple:
    crate, _, percent = text.partition("=")
    return crate, float(percent)


def run_tests(crates: list) -> tuple:
    """Builds the tests with counters and runs them. Gives the programs and the folder of the compiler."""
    tests = side_by_side()
    counts = OUT / "counts"
    shutil.rmtree(counts, ignore_errors=True)
    # What the macros and build scripts count while they run is of no use here.
    os.environ |= {
        "CARGO_TARGET_DIR": str(OUT / "target"),
        "CARGO_INCREMENTAL": "0",
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "RUSTFLAGS": f"{os.environ.get('RUSTFLAGS', '')} -C instrument-coverage".strip(),
        "LLVM_PROFILE_FILE": str(OUT / "of-the-build/%p-%m.profraw"),
    }
    programs = tests.build([arg for crate in crates for arg in ("-p", crate)])
    known, target = tests.packages()
    # Crates that a test compiles itself are not measured.
    del os.environ["RUSTFLAGS"], os.environ["CARGO_TARGET_DIR"]
    os.environ["LLVM_PROFILE_FILE"] = str(counts / "%p-%m.profraw")
    os.environ.setdefault("DAMAGE_SECONDS", "2")
    tools = tests.compiler()
    _, is_good = tests.run_all(programs, known, target, tools)
    shutil.rmtree(OUT / "of-the-build", ignore_errors=True)
    return ([p["executable"] for p in programs], tools[0]) if is_good else sys.exit(1)


def measure(crates: list, html: Path | None) -> list:
    """What `llvm-cov` says of each file."""
    programs, sysroot = run_tests(crates)
    merged = OUT / "all.profdata"
    counts = [str(p) for p in (OUT / "counts").glob("*.profraw")]
    subprocess.run([llvm_tool(sysroot, "llvm-profdata"), "merge", "-sparse", *counts, "-o", merged], check=True)
    objects = [programs[0], *(arg for program in programs[1:] for arg in ("-object", program))]
    about = [f"--instr-profile={merged}", *objects, *(str(ROOT / "crates" / crate / "src") for crate in crates)]
    cov = llvm_tool(sysroot, "llvm-cov")
    if html:
        subprocess.run([cov, "show", "--format=html", f"--output-dir={html}", *about], check=True)
    said = subprocess.run([cov, "export", "--summary-only", *about], check=True, stdout=subprocess.PIPE, text=True)
    return json.loads(said.stdout)["data"][0]["files"]


def report(files: list, cold: int) -> dict:
    """Prints the shares, and gives that of the lines of each crate."""
    crates: dict = {}
    for file in files:
        file["path"] = Path(file["filename"]).relative_to(ROOT)
        count = crates.setdefault(file["path"].parts[1], Counter())
        for what in ("lines", "functions", "regions"):
            count[what] += file["summary"][what]["count"]
            count[f"{what} run"] += file["summary"][what]["covered"]
    share = lambda count, what: 100 * count[f"{what} run"] / max(count[what], 1)
    print(f"\n{'crate':20} {'lines run':>16} {'lines':>7} {'functions':>10} {'regions':>8}")
    rows = sorted(crates.items(), key=lambda row: share(row[1], "lines"))
    for name, c in [*rows, ("all", sum(crates.values(), Counter()))]:
        print(f"{name:20} {c['lines run']:7} of {c['lines']:5} {share(c, 'lines'):6.1f}% "
              f"{share(c, 'functions'):9.1f}% {share(c, 'regions'):7.1f}%")
    print(f"\nThe {cold} files with the most lines that no test runs:")
    missed = lambda file: file["summary"]["lines"]["count"] - file["summary"]["lines"]["covered"]
    for file in sorted(files, key=missed, reverse=True)[:cold]:
        print(f"{missed(file):5} lines  {file['summary']['lines']['percent']:5.1f}% run  {file['path']}")
    return {name: share(count, "lines") for name, count in crates.items()}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-p", "--package", action="append", help="a crate under crates/ (may be repeated)")
    parser.add_argument("--min", action="append", default=[], type=least, metavar="CRATE=PERCENT")
    parser.add_argument("--cold", type=int, default=20, help="how many files to list")
    parser.add_argument("--html", type=Path, help="a folder for the sources with their counts")
    args = parser.parse_args()
    os.chdir(ROOT)
    crates = args.package or sorted(p.parent.name for p in ROOT.glob("crates/*/Cargo.toml"))
    share = report(measure(crates, args.html), args.cold)
    low = [f"{crate}: {share.get(crate, 0):.1f}% of the lines, at least {least}%"
           for crate, least in args.min if share.get(crate, 0) < least]
    if low:
        sys.exit("error: the tests run too few lines\n  " + "\n  ".join(low))


if __name__ == "__main__":
    main()
