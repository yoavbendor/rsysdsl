#!/usr/bin/env python3
"""`cargo test`, with the test programs side by side: scripts/test-side-by-side.py [packages, default --workspace]

`cargo test` runs one test program after another, and most of ours keep one processor busy. This builds them as cargo
does, runs as many at a time as there are processors (or JOBS), and then the examples in the documentation with cargo
itself. Each program runs in the folder and with the variables that cargo gives it. A program that fails is shown in
full at the end. The tests that check a model against the SysML library read it from a cache (~/.cache/sysmlv2),
which costs half a second; making it costs twelve. One program makes it before the others start, or each of them would.
The times are kept in target/test-times.json, so that the longest begin first the next time.
"""
import json
import os
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CARGO = os.environ.get("CARGO", "cargo")
# A quick program that needs the SysML library.
FILLS_THE_LIBRARY_CACHE = "crates/sysml-micro/tests/audited_behavior.rs"


def build(arguments: list) -> list:
    """Builds the test programs, and gives what cargo says of each."""
    command = [CARGO, "test", *arguments, "--no-run", "--message-format=json-render-diagnostics"]
    done = subprocess.run(command, stdout=subprocess.PIPE, text=True)
    if done.returncode:
        sys.exit(done.returncode)
    messages = [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]
    artifacts = [m for m in messages if m["reason"] == "compiler-artifact"]
    return [a for a in artifacts if a["executable"] and a["profile"]["test"]]


def packages() -> tuple:
    """What cargo knows of each package, by its id, and the folder of all that is built."""
    command = [CARGO, "metadata", "--no-deps", "--format-version=1"]
    data = json.loads(subprocess.run(command, stdout=subprocess.PIPE, text=True, check=True).stdout)
    return {p["id"]: p for p in data["packages"]}, Path(data["target_directory"])


def compiler() -> tuple:
    """The folders of the compiler in use and of its libraries."""
    ask = lambda what: subprocess.run(["rustc", "--print", what], stdout=subprocess.PIPE, text=True, check=True)
    return Path(ask("sysroot").stdout.strip()), ask("target-libdir").stdout.strip()


def surroundings(package: dict, target: Path, tools: tuple) -> dict:
    """The variables that a program finds when cargo starts it."""
    paths = [str(target / "debug/deps"), tools[1], os.environ.get("LD_LIBRARY_PATH", "")]
    return {
        **os.environ,
        "CARGO": str(tools[0] / "bin/cargo"),
        # A package may bring a `rust-toolchain.toml` (`quote` does). Without this, a test that compiles such a
        # package lets rustup download what the file names, and two that do so at once disturb each other.
        "RUSTUP_TOOLCHAIN": tools[0].name,
        "CARGO_MANIFEST_DIR": str(Path(package["manifest_path"]).parent),
        "CARGO_PKG_NAME": package["name"],
        "CARGO_PKG_VERSION": package["version"],
        "LD_LIBRARY_PATH": ":".join(p for p in paths if p),
    }


def run(program: dict, package: dict, target: Path, tools: tuple) -> dict:
    name = f"{package['name']} {Path(program['target']['src_path']).relative_to(Path(package['manifest_path']).parent)}"
    start = time.monotonic()
    done = subprocess.run([program["executable"]], cwd=Path(package["manifest_path"]).parent, text=True,
                          errors="replace", env=surroundings(package, target, tools), stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    seconds = time.monotonic() - start
    totals = re.search(r"^test result: .*?(\d+) passed; (\d+) failed; (\d+) ignored", done.stdout, re.M)
    passed = int(totals[1]) if totals else 0
    # A program that ends well without a word on its tests has not run them.
    is_good = done.returncode == 0 and totals is not None
    print(f"{'ok    ' if is_good else 'FAILED'} {seconds:6.1f} s {passed:4} tests  {name}", flush=True)
    return {"name": name, "good": is_good, "seconds": seconds, "passed": passed, "text": done.stdout,
            "code": done.returncode}


def run_all(programs: list, known: dict, target: Path, tools: tuple) -> tuple:
    """Runs the programs, the longest first, and gives their results and whether all are good."""
    kept = target / "test-times.json"
    times = json.loads(kept.read_text()) if kept.exists() else {}
    programs.sort(key=lambda p: -times.get(p["target"]["src_path"], 1e9))
    start = time.monotonic()
    one = lambda program: run(program, known[program["package_id"]], target, tools)
    fills = [p for p in programs if p["target"]["src_path"] == str(ROOT / FILLS_THE_LIBRARY_CACHE)]
    programs = fills + [p for p in programs if p not in fills]
    results = [one(p) for p in fills]
    with ThreadPoolExecutor(int(os.environ.get("JOBS") or os.cpu_count() or 1)) as pool:
        results += pool.map(one, programs[len(fills):])
    times.update({p["target"]["src_path"]: round(r["seconds"], 2) for p, r in zip(programs, results)})
    kept.write_text(json.dumps(times, indent=0))
    failed = [r for r in results if not r["good"]]
    for result in failed:
        print(f"\n===== {result['name']} (exit {result['code']})\n{result['text']}")
    print(f"\n{len(results)} programs, {sum(r['passed'] for r in results)} tests passed, {len(failed)} programs failed: "
          f"{sum(r['seconds'] for r in results):.0f} s of work in {time.monotonic() - start:.0f} s", flush=True)
    return results, not failed


def main() -> int:
    arguments = sys.argv[1:] or ["--workspace"]
    os.chdir(ROOT)
    programs = build(arguments)
    known, target = packages()
    _, is_good = run_all(programs, known, target, compiler())
    documentation = subprocess.run([CARGO, "test", *arguments, "--doc"]).returncode
    return documentation if is_good else 1


if __name__ == "__main__":
    sys.exit(main())
