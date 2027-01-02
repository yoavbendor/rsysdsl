#!/usr/bin/env python3
"""Plant bugs in the code whose answers people trust, one at a time, and see whether a test notices.

A test suite that is green proves nothing if it would also be green with a bug in the code. `cargo
mutants` changes one operator or empties one function, builds, and runs the tests. A bug that nobody
notices is a missing test, or code that makes no difference. Those that are known are in
`tests/planted-bugs.txt`; a new one fails the run. That file may only get shorter: a line that no longer
holds fails the run too.

    scripts/planted-bugs.py                      all of it (hours)
    scripts/planted-bugs.py --shard 3/4          one part; CI takes the next part every week
    scripts/planted-bugs.py --file crates/sysml-core/src/quantity.rs

Needs `cargo install cargo-mutants --locked`.
"""

import argparse
import json
import os
import re
import resource
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tests/planted-bugs.txt"

# The trusted core: each file, the crates whose tests have to notice, and which of its integration tests
# beside the unit tests (each bug costs a build and a run of all of them).
LIFT_TESTS = ["fixed_point", "no_detail_lost", "nothing_lost_silently", "behavior_roundtrip"]
LIFT = ("sysml-lift", LIFT_TESTS + ["canonical_roundtrip", "software_rules", "library_packages"])
# `behavior_roundtrip` builds a crate that uses the writer, again for each bug in it.
EMIT = ("sysml-lift,sysml-emit", [test for test in LIFT[1] if test != "behavior_roundtrip"])
REQUIREMENTS = ("sysml-analyze", ["audit_gates", "satisfied_requirements", "change_impact"])
SIMULATED = ("sysml-micro", ["simulation_truth", "hybrid_rust_msysml", "wasm_execution"])
CALCULATED = ("sysml-micro", [*SIMULATED[1], "math_oracle"])
NETWORK_TEXT = ("sysml-net", ["text_network"])
PROCESSOR = ("sysml-net", ["processor", "tcam_egress"])
# From the queue of a port to the listener.
WIRE = (
    "sysml-net",
    [
        *["ports", "switch_tables", "frame_clocks", "shaping", "traffic_telemetry"],
        *["packet_buffer_and_cells", "cut_through", "tcam_egress", "processor", "multicast"],
        *["phase3_mipi_pipeline", "startup", "pdelay", "external_injection_coverage"],
    ],
)
SWITCH_CPU = (
    "sysml-net",
    [
        *["multicast", "multicast_control", "switch_management", "coverage_hardening"],
        *["cut_through", "service_discovery"],
    ],
)
# What is in a frame, and what a switch's rules do with it.
FRAMES = (
    "sysml-net",
    [
        *["packet_edits", "packet_window", "packet_buffer_and_cells", "tcam_egress", "tcam_ingress"],
        *["traffic_telemetry", "coverage_hardening", "external_injection_coverage"],
    ],
)
# What is refused in a `.msysml` model.
CHECKED = (
    "sysml-micro",
    [
        "planted_errors",
        "shared_planted_errors",
        "guardrail_parity",
        "audited_behavior",
        "diagnostic_lines",
        "small_mistakes",
    ],
)
# The same for what the parts, the ports and the formulas of a model may be.
KINDS = ("sysml-micro", [*CHECKED[1], "codes", "every_construct", "patches", "requirements_on_a_part", "laws_as_text"])
READING = (
    "sysml-micro",
    [
        *["planted_errors", "shared_planted_errors", "planted_reading", "guardrail_parity"],
        *["diagnostic_lines", "small_mistakes", "analyze_via_msysml", "laws_as_text", "codes"],
        *["review_requirements", "review_formulas", "review_model"],
    ],
)
# The model that a text stands for, and the SysML that is written for it.
BUILDING = (
    "sysml-micro",
    [
        *["patches", "session", "every_construct", "planted_errors", "planted_reading"],
        *["small_mistakes", "diagnostic_lines", "guardrail_parity", "laws_as_text", "codes"],
        *["ir_coverage_oracle", "audited_behavior", "analyze_via_msysml", "review_model"],
        "observability",
    ],
)
# What the review of requirements says, and what a requirement is about.
REVIEW = (
    "sysml-micro",
    [
        "review_requirements",
        "review_formulas",
        "review_model",
        "observability",
        "requirements_on_a_part",
        "analyze_via_msysml",
    ],
)

# The report of `rsysdsl review`, as a whole.
REPORT = ("sysml-micro,sysml-analyze", ["review_report"])
# The style rules, and the table from each requirement to what satisfies and tests it.
STYLE = ("sysml-analyze", ["style_warnings", "trace_table"])
DESIGNS = ("sysml-analyze", ["refute", "audit_gates", "requirements_on_a_part"])
DECISIONS = ("sysml-analyze", ["codependence", "change_impact", "trade_study", "requirement_levels"])

CORE = {
    "crates/sysml-analyze/src/review.rs": REPORT,
    "crates/sysml-analyze/src/review/unused.rs": REPORT,
    "crates/sysml-analyze/src/advice.rs": REPORT,
    # What a model weighs, draws, costs, and how long a signal takes through it.
    # Whether some design keeps all requirements, and how a report shows a number.
    "crates/sysml-analyze/src/refute.rs": DESIGNS,
    "crates/sysml-analyze/src/design_space.rs": DESIGNS,
    "crates/sysml-analyze/src/design_space/judge.rs": DESIGNS,
    "crates/sysml-analyze/src/numbers.rs": DESIGNS,
    "crates/sysml-analyze/src/satisfied_parts.rs": DESIGNS,
    # Which requirements depend on each other, what a change reaches, and which design is best.
    "crates/sysml-analyze/src/codependence.rs": DECISIONS,
    "crates/sysml-analyze/src/blast_radius.rs": DECISIONS,
    "crates/sysml-analyze/src/trade_study.rs": DECISIONS,
    "crates/sysml-analyze/src/unsaid.rs": DECISIONS,
    "crates/sysml-analyze/src/budget.rs": ("sysml-analyze", ["budgets"]),
    "crates/sysml-analyze/src/budget/chain.rs": ("sysml-analyze", ["budgets"]),
    "crates/sysml-analyze/src/budget/timing.rs": ("sysml-analyze", ["budgets"]),
    "crates/sysml-analyze/src/roles.rs": ("sysml-analyze", ["budgets"]),
    "crates/sysml-analyze/src/lint.rs": STYLE,
    "crates/sysml-analyze/src/lint/shape.rs": STYLE,
    "crates/sysml-analyze/src/lint/steps.rs": STYLE,
    "crates/sysml-analyze/src/lint/reuse.rs": STYLE,
    "crates/sysml-analyze/src/trace.rs": STYLE,
    "crates/sysml-analyze/src/trace/index.rs": STYLE,
    "crates/sysml-core/src/units.rs": ("sysml-core", []),
    "crates/sysml-core/src/quantity.rs": ("sysml-core", []),
    "crates/sysml-core/src/one_unit.rs": ("sysml-core", []),
    "crates/sysml-analyze/src/audit.rs": ("sysml-analyze", ["audit_gates", "satisfied_requirements"]),
    "crates/sysml-analyze/src/audit/readiness.rs": ("sysml-analyze", ["audit_gates"]),
    # Which requirements are satisfied and tested, and what a change of one reaches.
    "crates/sysml-analyze/src/blast_radius/index.rs": REQUIREMENTS,
    "crates/sysml-analyze/src/blast_radius/reach.rs": REQUIREMENTS,
    "crates/sysml-analyze/src/blast_radius/search.rs": REQUIREMENTS,
    "crates/sysml-analyze/src/requirement_checks.rs": ("sysml-analyze", ["audit_gates"]),
    "crates/sysml-analyze/src/expr_eval.rs": (
        "sysml-analyze",
        [
            *["audit_gates", "requirement_values", "expression_values"],
            *["requirement_levels", "requirements_on_a_part"],
        ],
    ),
    "crates/sysml-ir/src/expr.rs": ("sysml-ir", []),
    "crates/sysml-ir/src/names.rs": ("sysml-ir", []),
    "crates/sysml-ir/src/verdict.rs": ("sysml-ir", []),
    # A value of a Rust object as SysML, and read back.
    "crates/sysml-ir/src/values.rs": (
        "sysml-net,sysml-dsl,sysml-ir",
        ["value_kinds", "values", "sysml_roundtrip", "net_import", "rust_model", "library", "text_network"],
    ),
    "crates/sysml-ir/src/scope.rs": (
        "sysml-ir,sysml-lift,sysml-dsl",
        ["same_names", "same_names_everywhere", "decoys", "inner_definitions"],
    ),
    "crates/sysml-analyze/src/sw_rules.rs": ("sysml-lift", ["software_rules"]),
    "crates/sysml-macros/src/expr_transpile.rs": ("sysml-macros", []),
    # What SysML says is read, and written again.
    "crates/sysml-lift/src/lift.rs": LIFT,
    "crates/sysml-lift/src/lift/definitions.rs": LIFT,
    "crates/sysml-lift/src/lift/parts.rs": LIFT,
    "crates/sysml-lift/src/lift/usages.rs": LIFT,
    "crates/sysml-lift/src/lift/words.rs": LIFT,
    "crates/sysml-lift/src/behavior.rs": LIFT,
    "crates/sysml-emit/src/emit.rs": EMIT,
    "crates/sysml-emit/src/text.rs": EMIT,
    "crates/sysml-emit/src/units.rs": EMIT,
    "crates/sysml-emit/src/attributes.rs": EMIT,
    "crates/sysml-emit/src/structure.rs": EMIT,
    "crates/sysml-emit/src/requirements.rs": EMIT,
    "crates/sysml-emit/src/behavior.rs": EMIT,
    "crates/sysml-emit/src/metadata.rs": EMIT,
    "crates/sysml-sim/src/bfs.rs": ("sysml-sim", []),
    "crates/sysml-analyze/src/ir_behavior.rs": ("sysml-micro", ["shared_planted_errors"]),
    "crates/sysml-analyze/src/freeze.rs": ("sysml-micro", ["shared_planted_errors"]),
    "crates/sysml-micro/src/review/amounts.rs": REVIEW,
    "crates/sysml-micro/src/review/applies.rs": REVIEW,
    "crates/sysml-micro/src/review/compare.rs": REVIEW,
    "crates/sysml-micro/src/review/complete.rs": REVIEW,
    "crates/sysml-micro/src/review/levels.rs": REVIEW,
    "crates/sysml-micro/src/review/limits.rs": REVIEW,
    "crates/sysml-micro/src/review/mod.rs": REVIEW,
    "crates/sysml-micro/src/review/names.rs": REVIEW,
    "crates/sysml-micro/src/review/observe.rs": REVIEW,
    "crates/sysml-micro/src/review/reqs.rs": REVIEW,
    "crates/sysml-micro/src/review/tests_of.rs": REVIEW,
    "crates/sysml-micro/src/review/words.rs": REVIEW,
    "crates/sysml-micro/src/observable.rs": REVIEW,
    # How a `.msysml` text is read, which unit a formula has, and where a finding stands.
    "crates/sysml-micro/src/infer.rs": READING,
    "crates/sysml-micro/src/expr_text.rs": READING,
    "crates/sysml-micro/src/lexer.rs": READING,
    "crates/sysml-micro/src/source_map.rs": READING,
    "crates/sysml-micro/src/parse_util.rs": READING,
    "crates/sysml-micro/src/session.rs": BUILDING,
    "crates/sysml-micro/src/lower.rs": BUILDING,
    "crates/sysml-micro/src/lower_ir_ext.rs": BUILDING,
    "crates/sysml-micro/src/sysml_text.rs": BUILDING,
    "crates/sysml-micro/src/subject.rs": REVIEW,
    "crates/sysml-micro/src/safety_labels.rs": REVIEW,
    # A network as text: what is read wrong here is simulated wrong, and passes.
    "crates/sysml-micro/src/net_block.rs": ("sysml-micro", []),
    "crates/sysml-net/src/net/text/line.rs": NETWORK_TEXT,
    "crates/sysml-net/src/net/text/mod.rs": NETWORK_TEXT,
    "crates/sysml-net/src/net/text/node.rs": NETWORK_TEXT,
    "crates/sysml-net/src/net/text/traffic.rs": NETWORK_TEXT,
    "crates/sysml-net/src/sim/external.rs": (
        "sysml-net",
        ["external_injection_coverage", "feed_and_control"],
    ),
    # What a processor and its RAM do with the frames, and how large those are.
    "crates/sysml-net/src/sim/cpu.rs": PROCESSOR,
    "crates/sysml-net/src/sim/sizes.rs": PROCESSOR,
    # What a switch's CPU does, and where copies of a frame go.
    "crates/sysml-net/src/net/packet.rs": FRAMES,
    "crates/sysml-net/src/sim/classify.rs": FRAMES,
    "crates/sysml-net/src/sim/igmp.rs": SWITCH_CPU,
    "crates/sysml-net/src/sim/l2.rs": (
        "sysml-net",
        ["switch_tables", "l2_forwarding", "coverage_hardening", "packet_buffer_and_cells"],
    ),
    "crates/sysml-net/src/sim/receive.rs": WIRE,
    "crates/sysml-net/src/sim/transmit.rs": WIRE,
    "crates/sysml-net/src/sim/pipeline.rs": (
        "sysml-net",
        [
            *["frame_clocks", "phase3_mipi_pipeline", "processor", "startup"],
            "phase5_ecu_fps_sync",
        ],
    ),
    "crates/sysml-net/src/sim/mcast.rs": SWITCH_CPU,
    "crates/sysml-net/src/sim/mcu.rs": SWITCH_CPU,
    "crates/sysml-micro/src/wasm_jit.rs": SIMULATED,
    "crates/sysml-micro/src/wasm_machine.rs": SIMULATED,
    "crates/sysml-micro/src/parse_behavior.rs": (
        "sysml-micro",
        [*SIMULATED[1], "analyze_via_msysml"],
    ),
    # What a `.msysml` model computes.
    "crates/sysml-micro/src/wasm_encode.rs": CALCULATED,
    "crates/sysml-micro/src/wasm_run.rs": CALCULATED,
    "crates/sysml-micro/src/wasm_math.rs": CALCULATED,
    "crates/sysml-micro/src/wasm_expr.rs": CALCULATED,
    "crates/sysml-micro/src/wasm_objects.rs": CALCULATED,
    "crates/sysml-micro/src/units_in_calls.rs": ("sysml-micro", ["laws_as_text"]),
    "crates/sysml-micro/src/law_of_part.rs": ("sysml-micro", ["laws_as_text"]),
    "crates/sysml-micro/src/check_names.rs": CHECKED,
    "crates/sysml-micro/src/check_references.rs": CHECKED,
    "crates/sysml-micro/src/check_unconnected.rs": CHECKED,
    "crates/sysml-micro/src/check_unused.rs": CHECKED,
    "crates/sysml-micro/src/check_ports.rs": KINDS,
    "crates/sysml-micro/src/check_behavior.rs": KINDS,
    "crates/sysml-micro/src/check_exprs.rs": KINDS,
    "crates/sysml-micro/src/check_types.rs": KINDS,
    "crates/sysml-micro/src/check_pl_safety.rs": KINDS,
    "crates/sysml-micro/src/inherit_types.rs": KINDS,
    "crates/sysml-micro/src/logic_solver.rs": KINDS,
    "crates/sysml-micro/src/parser.rs": KINDS,
}


def stable(name: str) -> str:
    """Without the line and column, which change with every edit above them."""
    return re.sub(r"^([^:]+):\d+:\d+: ", r"\1: ", name)


def known() -> Counter:
    lines = (line.split("  # ")[0].strip() for line in KNOWN.read_text().splitlines())
    return Counter(line for line in lines if line and not line.startswith("#"))


def plant(file: str, shard: str | None, jobs: int, out: Path) -> dict[str, str]:
    """The outcome (`CaughtMutant`, `MissedMutant`, `Timeout`, `Unviable`) of each planted bug."""
    packages, tests = CORE[file]
    command = ["cargo", "mutants", "--file", file, "--output", str(out), "--jobs", str(jobs)]
    command += ["--test-package", packages, "--timeout", "60", "--no-shuffle", "--colors=never"]
    if shard:
        command += ["--shard", shard]
    which = ["--lib"] + [arg for test in tests for arg in ("--test", test)]
    if file.split("/")[1] != packages:
        # `cargo mutants` first runs the tests without a bug, but looks for them in the crate of the file.
        of = [arg for package in packages.split(",") for arg in ("-p", package)]
        subprocess.run(["cargo", "test", "-q", *of, *which], cwd=ROOT, check=True)
        command += ["--baseline", "skip"]
    # As `--cargo-arg`, and not after `--`: else every test of the crate is built for each bug.
    command += [f"--cargo-arg={arg}" for arg in which]
    out.mkdir(parents=True, exist_ok=True)
    # Each copy of the repository builds for itself.
    env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
    # Only one function changes from bug to bug: 6 s for each and not 20.
    env["CARGO_INCREMENTAL"] = "1"
    # A bug can make a loop endless that collects something: it ends at 4 GiB, before the machine is full.
    limit = lambda: resource.setrlimit(resource.RLIMIT_AS, (4 << 30, 4 << 30))
    done = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, env=env, preexec_fn=limit)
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
        found = plant(file, args.shard, args.jobs, args.out / file.replace("/", "_"))
        counts = Counter(found.values())
        print(f"{file}: {len(found)} planted, {dict(counts)}", flush=True)
        results |= found

    missed = Counter(stable(name) for name, how in results.items() if how == "MissedMutant")
    noticed = sum(how in ("CaughtMutant", "Timeout") for how in results.values())
    expected = known()
    new = missed - expected
    # A name stands for each place in a function where the same bug fits; all must be noticed.
    # In a part of the bugs (`--shard`), one that is not there says nothing.
    ran = tuple(f"{file}:" for file in args.file or CORE)
    gone = [name for name in expected if name.startswith(ran) and not missed[name] and not args.shard]
    for name in new.elements():
        print(f"NOBODY NOTICES: {name}")
    for name in gone:
        print(f"now noticed or not there, remove it from {KNOWN.name}: {name}")
    if new or gone:
        sys.exit(1)
    print(f"ok: {noticed} noticed, {sum(missed.values())} known not to be")


if __name__ == "__main__":
    main()
