#!/usr/bin/env python3
"""Plant bugs in the code whose answers people trust, one at a time, and see whether a test notices.

A test suite that is green proves nothing if it would also be green with a bug in the code. `cargo
mutants` changes one operator or empties one function, builds, and runs the tests. A bug that nobody
notices is a missing test, or code that makes no difference. Those that are known are in
`tests/planted-bugs.txt`; a new one fails the run. That file may only get shorter: a line that no longer
holds fails the run too.

    scripts/planted-bugs.py                      all of it (hours)
    scripts/planted-bugs.py --shard 3/20         one part; CI takes the next part every night
    scripts/planted-bugs.py --file crates/sysml-core/src/quantity.rs

Needs `cargo install cargo-mutants --locked`.
"""

import argparse
import json
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tests/planted-bugs.txt"

# The trusted core: each file, and the crates whose tests have to notice.
CORE = {
    "crates/sysml-core/src/units.rs": ["sysml-core", "sysml-emit"],
    "crates/sysml-core/src/quantity.rs": ["sysml-core"],
    "crates/sysml-emit/src/audit.rs": ["sysml-emit", "sysml-lift"],
    "crates/sysml-lift/src/behavior.rs": ["sysml-lift"],
    "crates/sysml-sim/src/bfs.rs": ["sysml-sim"],
}


def stable(name: str) -> str:
    """Without the line and column, which change with every edit above them."""
    return re.sub(r"^([^:]+):\d+:\d+: ", r"\1: ", name)


def known() -> Counter:
    lines = (line.split("  # ")[0].strip() for line in KNOWN.read_text().splitlines())
    return Counter(line for line in lines if line and not line.startswith("#"))


def plant(file: str, packages: list[str], shard: str | None, jobs: int, out: Path) -> dict[str, str]:
    """The outcome (`CaughtMutant`, `MissedMutant`, `Timeout`, `Unviable`) of each planted bug."""
    command = ["cargo", "mutants", "--file", file, "--output", str(out), "--jobs", str(jobs)]
    command += ["--test-package", ",".join(packages), "--timeout", "120", "--no-shuffle", "--colors=never"]
    if shard:
        command += ["--shard", shard]
    out.mkdir(parents=True, exist_ok=True)
    # Each copy of the repository builds for itself; the random tests are kept short.
    env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
    env |= {"AGREEMENT_COUNT": "20", "DAMAGE_SECONDS": "2"}
    done = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, env=env)
    outcomes = out / "mutants.out/outcomes.json"
    if done.returncode not in (0, 2, 3) or not outcomes.exists():
        if "No mutants" in done.stdout + done.stderr:
            return {}
        sys.exit(f"cargo mutants failed on {file}:\n{done.stdout[-3000:]}{done.stderr[-3000:]}")
    found = json.loads(outcomes.read_text())["outcomes"]
    return {o["scenario"]["Mutant"]["name"]: o["summary"] for o in found if "Mutant" in o["scenario"]}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--shard", help="K/N: part K (from 0) of N")
    parser.add_argument("--file", action="append", choices=CORE, help="only this file")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--out", type=Path, default=ROOT / "target/planted-bugs")
    args = parser.parse_args()

    results: dict[str, str] = {}
    for file in args.file or CORE:
        found = plant(file, CORE[file], args.shard, args.jobs, args.out / Path(file).stem)
        counts = Counter(found.values())
        print(f"{file}: {len(found)} planted, {dict(counts)}", flush=True)
        results |= found

    missed = Counter(stable(name) for name, how in results.items() if how == "MissedMutant")
    noticed = Counter(stable(name) for name, how in results.items() if how in ("CaughtMutant", "Timeout"))
    expected = known()
    new = missed - expected
    # A name stands for each place in a function where the same bug fits; all must be noticed.
    gone = [name for name in expected if noticed[name] and not missed[name] and not args.shard]
    for name in new.elements():
        print(f"NOBODY NOTICES: {name}")
    for name in gone:
        print(f"now noticed, remove it from {KNOWN.name}: {name}")
    if new or gone:
        sys.exit(1)
    print(f"ok: {sum(noticed.values())} noticed, {sum(missed.values())} known not to be")


if __name__ == "__main__":
    main()
