#!/usr/bin/env python3
"""`cargo test`, with the test programs side by side: scripts/test-side-by-side.py [packages, default --workspace]

`cargo test` runs one test program after another, and most of ours keep one processor busy. This builds them as cargo
does, runs as many at a time as there are processors (or JOBS), and then the examples in the documentation with cargo
itself. Each program runs in the folder and with the variables that cargo gives it. A program that fails is shown in
full at the end. The times are kept in target/test-times.json, so that the longest begin first the next time.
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


def main() -> int:
    arguments = sys.argv[1:] or ["--workspace"]
    os.chdir(ROOT)
    programs = build(arguments)
    (known, target), tools = packages(), compiler()
    kept = target / "test-times.json"
    times = json.loads(kept.read_text()) if kept.exists() else {}
    programs.sort(key=lambda p: -times.get(p["target"]["src_path"], 1e9))
    start = time.monotonic()
    with ThreadPoolExecutor(int(os.environ.get("JOBS") or os.cpu_count() or 1)) as pool:
        results = list(pool.map(lambda p: run(p, known[p["package_id"]], target, tools), programs))
    times.update({p["target"]["src_path"]: round(r["seconds"], 2) for p, r in zip(programs, results)})
    kept.write_text(json.dumps(times, indent=0))
    failed = [r for r in results if not r["good"]]
    for result in failed:
        print(f"\n===== {result['name']} (exit {result['code']})\n{result['text']}")
    print(f"\n{len(results)} programs, {sum(r['passed'] for r in results)} tests passed, {len(failed)} programs failed: "
          f"{sum(r['seconds'] for r in results):.0f} s of work in {time.monotonic() - start:.0f} s", flush=True)
    documentation = subprocess.run([CARGO, "test", *arguments, "--doc"]).returncode
    return 1 if failed else documentation


if __name__ == "__main__":
    sys.exit(main())
