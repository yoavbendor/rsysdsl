#!/usr/bin/env python3
"""The golden record: what the tool prints for every example, kept in `golden/` and compared.

A cleanup must change none of it, byte for byte. A change that is meant to alter an output runs
`--write` in the same commit, so the review shows what became different.

  golden/<model>/*         emitted SysML and the answers of the model commands
  golden/scenarios.json    the verdicts of every registered simulation scenario
  golden/network/*         check, element graph and run summary of the reference network, and
                           the run summaries of the models of `examples/network_live`
  golden/hashes.txt        SHA-256 of outputs too long to keep (lifted Rust, viewer pages, run logs)
  golden/instructions.json instructions of our own code in typical runs and with large models
                           (`--instructions`; needs valgrind and the pinned compiler's release
                           build), within 3 %

Usage: scripts/golden.py [--write] [--instructions]     (builds the release binaries it runs)
"""

import argparse
import difflib
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GOLDEN = ROOT / "golden"
NETWORK = "crates/sysml-net/sysml/NetSensorsRef.sysml"
BUILT_IN = ["apollo11-model", "embedded-flight-controller", "microwave", "dishwasher",
            "power-tools-family", "power-tools-line", "ptp-switch"]
# Examples the CLI does not hold: their own `emit` binary writes the model.
OWN_EMIT = ["automotive-aeb", "bicycle", "earth-water-cycle", "px4-fmuv6x", "solar-system", "starter-model"]
MODEL_COMMANDS = {
    "audit.json": ["audit", "--stdlib", "--strict"],
    "lint.json": ["lint"],
    "tbd.json": ["tbd"],
    "budget.json": ["budget"],
    "elevate.json": ["elevate"],
    "trace-matrix.md": ["trace-matrix", "--format", "markdown"],
}
INSTRUCTION_RUNS = {
    "audit": ["audit", "--files", "golden/dishwasher/model.sysml", "--stdlib", "--strict"],
    "net-sim": ["net-sim", NETWORK, "--set", "sim.duration=0.2 [s]"],
    "net-check": ["net-check", "{large}"],
    "audit, many elements": ["audit", "{many}"],
    "lift, many elements": ["lift", "{many}"],
}
# 32 cameras behind six switches: what the buffer bounds cost on a network of a real size.
LARGE = ["net-config", "--sensors", "32", "--switches", "6", "--topology", "tree", "--ecus", "2"]
TOLERANCE = 0.03


def many_elements(count: int = 500) -> str:
    """A model with `count` of everything. Work that is done again for each of them for all the others
    shows here, and not in the examples."""
    each = """
    requirement def R{i} {{ attribute m; doc /* Part {i} shall last. */ }}
    part def S{i} {{ attribute a = {i}; part inner : S{next}; satisfy requirement : R{i} {{ :>> m = a; }} }}
    verification def V{i} {{ objective {{ verify requirement : R{i}; }} }}
    package Q{i} {{ part def Same; part def User {{ part one : Same; }} }}"""
    ends = "\n".join(f"part p{i} : S{i}; connection c{i} connect p{i}.inner to hub;" for i in range(count))
    every = "".join(each.format(i=i, next=i + 1) for i in range(count))
    return f"package Many {{ {every}\npart def S{count};\npart def All {{ part hub : S0; {ends} }} }}\n"


def build() -> tuple:
    """Build `rsysdsl`, `rsysdsl-examples` and the examples' own `emit` binaries; every example names its binary alike."""
    release = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release"
    subprocess.run(["cargo", "build", "--quiet", "--release", "-p", "sysml-cli", "-p", "showcase"], cwd=ROOT, check=True)
    subprocess.run(["cargo", "build", "--quiet", "--release", "-p", "network-live", "--example", "models_as_sysml"],
                   cwd=ROOT, check=True)
    own = {}
    (release / "emitted").mkdir(exist_ok=True)
    for model in OWN_EMIT:
        subprocess.run(["cargo", "build", "--quiet", "--release", "-p", model, "--bin", "emit"], cwd=ROOT, check=True)
        own[model] = release / "emitted" / model
        shutil.copy2(release / "emit", own[model])
    return release, own


def run(command: list, **kw) -> str:
    """The command's output. A non-zero exit code is part of the record, not a failure here."""
    done = subprocess.run([str(c) for c in command], cwd=ROOT, capture_output=True, text=True, **kw)
    note = "" if done.returncode == 0 else f"exit code {done.returncode}\n{done.stderr}"
    return note + done.stdout


def record_model(tool: Path, name: str, sysml: str, tmp: Path) -> dict:
    """The model and what the commands say about it."""
    file = tmp / f"{name}.sysml"
    file.write_text(sysml)
    # The outputs name the file: keep them free of the temporary folder.
    clean = lambda text: text.replace(f"{tmp}/", "")
    out = {f"{name}/model.sysml": sysml}
    for answer, command in MODEL_COMMANDS.items():
        out[f"{name}/{answer}"] = clean(run([tool, *command, "--files", file]))
    out[f"#{name}/lifted.json"] = clean(run([tool, "lift", file]))
    page = tmp / f"{name}.html"
    run([tool, "view", file, "-o", page])
    out[f"#{name}/view.html"] = clean(page.read_text())
    return out


def record_network(tool: Path, tmp: Path) -> dict:
    log = tmp / "run.jsonl"
    short = ["--set", "sim.duration=0.5 [s]"]
    summary = run([tool, "net-sim", NETWORK, *short, "--out", log]).replace(f"{tmp}/", "")
    return {
        "network/check.json": run([tool, "net-check", NETWORK]),
        "network/spec.json": run([tool, "net-sim", NETWORK, *short, "--spec"]),
        "network/summary.json": summary,
        "#network/run.jsonl": log.read_text(),
        "#network/import.rs": run([tool, "net-import", NETWORK]),
    }


def record_live_models(release: Path, tmp: Path) -> dict:
    """The runs of the networks written in Rust. They have what the reference network lacks: cameras,
    pipelines, switch rules, a managed switch, multicast and several time domains."""
    folder = tmp / "live"
    folder.mkdir()
    run([release / "examples" / "models_as_sysml", folder])
    out = {}
    for model in sorted(folder.glob("*.sysml")):
        log = model.with_suffix(".jsonl")
        out[f"network/{model.stem}.json"] = run([release / "rsysdsl", "net-sim", model, "--out", log]).replace(f"{folder}/", "")
        # The first line names the model's file.
        events = log.read_bytes().replace(f"{folder}/".encode(), b"")
        out[f"#network/{log.name}"] = hashlib.sha256(events).hexdigest()
    return out


def record(release: Path, own_emit: dict) -> dict:
    """Every output by its path in `golden/`; a leading `#` marks one kept as a hash."""
    with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor(4) as pool:
        tmp, tool, examples = Path(folder), release / "rsysdsl", release / "rsysdsl-examples"
        models = [(m, lambda m=m: run([examples, "emit", "--model", m, "--raw"])) for m in BUILT_IN]
        models += [(m, lambda m=m: run([own_emit[m]])) for m in OWN_EMIT]
        jobs = [pool.submit(lambda n=n, e=e: record_model(tool, n, e(), tmp)) for n, e in models]
        jobs.append(pool.submit(record_network, tool, tmp))
        jobs.append(pool.submit(record_live_models, release, tmp))
        jobs.append(pool.submit(lambda: {"scenarios.json": run([examples, "--pretty", "verify", "--scenario", "all"])}))
        out = {}
        for job in jobs:
            out |= job.result()
    hashes = [f"{hashlib.sha256(out.pop(k).encode()).hexdigest()}  {k[1:]}" for k in sorted(out) if k[0] == "#"]
    out["hashes.txt"] = "\n".join(hashes) + "\n"
    return out


def compare(new: dict) -> list:
    old = {str(p.relative_to(GOLDEN)): p.read_text()
           for p in GOLDEN.rglob("*") if p.is_file() and p.name != "instructions.json"}
    problems = []
    for name in sorted(old.keys() | new.keys()):
        if old.get(name) == new.get(name):
            continue
        lines = difflib.unified_diff(old.get(name, "").splitlines(), new.get(name, "").splitlines(),
                                     f"golden/{name}", "now", lineterm="", n=1)
        problems.append("\n".join(line[:300] for line, _ in zip(lines, range(40))))
    return problems


def instructions(tool: Path) -> dict:
    """Instructions of our own code in each run: the same on a busy and on an idle machine, unlike
    time. Without the C library, which picks other code for other processors."""
    with tempfile.TemporaryDirectory() as tmp:
        large = Path(tmp) / "large.sysml"
        run([tool, *LARGE, "-o", large])
        many = Path(tmp) / "many.sysml"
        many.write_text(many_elements())

        def count(name: str) -> int:
            args = [a.format(large=large, many=many) for a in INSTRUCTION_RUNS[name]]
            profile = Path(tmp) / f"{name.replace(' ', '')}.callgrind"
            run(["valgrind", "--tool=callgrind", f"--callgrind-out-file={profile}", tool, *args])
            return own_instructions(profile.read_text(), str(tool))

        with ThreadPoolExecutor() as pool:
            return dict(zip(INSTRUCTION_RUNS, pool.map(count, INSTRUCTION_RUNS)))


def own_instructions(profile: str, binary: str) -> int:
    """The sum of a callgrind profile's own costs in `binary`. The cost line after `calls=` belongs
    to the function called, which has lines of its own."""
    names, current, total, called = {}, None, 0, False
    for line in profile.splitlines():
        if found := re.match(r"(c?)ob=(\(\d+\))(?: (.+))?$", line):
            callee, key, name = found.groups()
            if name:
                names[key] = name
            if not callee:
                current = names[key]
        elif line.startswith("calls="):
            called = True
        elif re.match(r"[+*\-\d]", line):
            if current == binary and not called:
                total += int(line.split()[1])
            called = False
    assert total, f"no instructions of {binary} in the profile"
    return total


def compare_instructions(new: dict) -> list:
    old = json.loads((GOLDEN / "instructions.json").read_text())
    return [f"{name}: {new[name]:,} instructions, the record has {old[name]:,} ({new[name] / old[name] - 1:+.1%})"
            for name in new if abs(new[name] / old[name] - 1) > TOLERANCE]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--write", action="store_true", help="replace the record with what the tool says now")
    ap.add_argument("--instructions", action="store_true", help="also count instructions")
    args = ap.parse_args()

    release, own_emit = build()
    tool = release / "rsysdsl"
    new = record(release, own_emit)
    if args.write:
        for old in [p for p in GOLDEN.rglob("*") if p.is_file() and p.name != "instructions.json"]:
            old.unlink()
        for name, text in new.items():
            (GOLDEN / name).parent.mkdir(parents=True, exist_ok=True)
            (GOLDEN / name).write_text(text)
        if args.instructions:
            (GOLDEN / "instructions.json").write_text(json.dumps(instructions(tool), indent=2) + "\n")
        print(f"wrote {len(new)} records to golden/")
        return 0
    problems = compare(new) + (compare_instructions(instructions(tool)) if args.instructions else [])
    for p in problems:
        print(p, file=sys.stderr)
    print(f"{len(problems)} of {len(new)} records differ (scripts/golden.py --write accepts the new outputs)"
          if problems else f"ok: {len(new)} records unchanged")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
