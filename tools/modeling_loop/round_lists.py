#!/usr/bin/env python3
"""Every list a round starts from, in one command: emits the round's model, runs the finders with the project's own
arguments and writes their output to one file.

    round_lists.py PROJ N

PROJ is the project directory (ratchet.py lays it out; its config.json names the wiki and the emit binary), N the
round. Writes `PROJ/rounds/rNN/model.sysml` and `PROJ/rounds/rNN/lists.md`, one section per finder, and prints
where each section starts. The open disputes come first, then the runs that skip steps (`rsysdsl lint`), then the
finders that step 1 of the round brief names, run as that brief runs them: coverage, truth, behaviour_finder,
gap_report (all items and values only), req_finder (every open requirement item, by page) and part_finder. Each
finder still runs on its own too (the brief lists them), for a recheck after an edit.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

import ratchet as rt

T = Path(__file__).resolve().parent


def finders(proj: Path, model: Path, wiki: str) -> list[tuple[str, list[str]]]:
    """(title, argv) of each finder, with the arguments the round brief gives it."""
    log = str(rt.gap_log(proj))
    m = str(model)
    py = [sys.executable]
    return [
        ("coverage: the questions the model leaves open, by element", py + [str(T / "coverage.py"), m, "--open", "40"]),
        ("truth: values not on their cited line", py + [str(T / "truth.py"), m, wiki]),
        ("behaviour_finder: passages that describe what happens",
         py + [str(T / "behaviour_finder.py"), m, wiki, "--top", "15"]),
        ("gap_report: values and names the wiki states that the model lacks",
         py + [str(T / "gap_report.py"), m, wiki, "--log", log, "--top", "15"]),
        ("gap_report --values: only the values", py + [str(T / "gap_report.py"), m, wiki, "--log", log, "--values",
                                                       "--top", "20"]),
        ("req_finder: open requirement items (pick the batch of survey.md), unconnected requirements, ID drift",
         py + [str(T / "req_finder.py"), m, wiki, "--log", log, "--config", str(proj / "config.json"),
               "--crate", str(proj / "crate"), "--top", "50"]),
        ("part_finder: parts and values passages give the model's elements",
         py + [str(T / "part_finder.py"), m, wiki, "--top", "15"]),
    ]


def open_disputes(proj: Path) -> list[str]:
    p = proj / "disputes.jsonl"
    if not p.exists():
        return []
    rows = [json.loads(ln) for ln in p.read_text(encoding="utf-8").splitlines() if ln.strip()]
    return [json.dumps(r, ensure_ascii=False) for r in rows if r.get("status") == "open"]


def skipped_steps(model: Path) -> list[str]:
    """The events after which a run ends as if steps had been done that were not, from `rsysdsl lint`."""
    r = subprocess.run([str(rt.RSYSDSL), "lint", "--files", str(model)], capture_output=True, text=True)
    try:
        found = json.loads(r.stdout)["findings"]
    except (ValueError, KeyError):
        return [f"rsysdsl lint did not answer: {(r.stderr or r.stdout).strip()[-500:]}"]
    return [f"{f['element']}: {f['message']}" for f in found if f["code"] == "skipped_steps"]


def run(proj: Path, n: int) -> tuple[Path, list[tuple[str, int]]]:
    """Write the round's lists.md; return its path and (section title, first line) of each section."""
    cfg = json.loads((proj / "config.json").read_text(encoding="utf-8"))
    rdir = proj / "rounds" / f"r{n:02d}"
    rdir.mkdir(parents=True, exist_ok=True)
    model = rdir / "model.sysml"
    code, out = rt._cargo(proj, ["run", "--bin", cfg["bin"], "--", "-o", str(model), "--omit-std"])
    if code or not model.exists():
        raise SystemExit(f"emit failed: fix the crate first (cargo run --bin {cfg['bin']})\n{out[-2000:]}")
    disputes = open_disputes(proj)
    parts = [(f"open disputes ({len(disputes)}): fix or retract each", "\n".join(disputes) or "none")]
    skipped = skipped_steps(model)
    parts.append((f"skipped steps ({len(skipped)}): give each event a state of its own", "\n".join(skipped) or "none"))
    for title, argv in finders(proj, model, cfg["wiki"]):
        r = subprocess.run(argv, capture_output=True, text=True, cwd=proj)
        text = (r.stdout + (r.stderr if r.returncode and r.stderr else "")).rstrip() or "(nothing listed)"
        parts.append((title, text))
    lines = [f"# Round {n}: the lists (round_lists.py; model {model})", ""]
    index = []
    for title, text in parts:
        index.append((title, len(lines) + 1))
        lines += [f"## {title}", "", *text.splitlines(), ""]
    path = rdir / "lists.md"
    path.write_text("\n".join(lines), encoding="utf-8")
    return path, index


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("proj", type=Path)
    ap.add_argument("n", type=int)
    a = ap.parse_args(argv)
    path, index = run(a.proj.resolve(), a.n)
    print(f"wrote {path}; read it whole before you write plan.md. Sections:")
    for title, line in index:
        print(f"  line {line}: {title}")


if __name__ == "__main__":
    main()
