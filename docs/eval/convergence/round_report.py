#!/usr/bin/env python3
"""One line per round of a convergence project: what the loop measured, what the held-out set says, and the
reviewer's own reading of the round (written before the held-out score is looked at).

    round_report.py diff PROJ N            the source diff of round N against the round it was compared with
    round_report.py record PROJ N HELDOUT  append the round's numbers to PROJ/results.jsonl and print them
    round_report.py table PROJ...          the results as a markdown table

The reviewer's reading lives in PROJ/rounds/rNN/assessment.md, first line `verdict: better|same|worse` and
`precision: <0..1 estimate>`; record refuses to run without it, so the held-out number cannot colour it.
"""

from __future__ import annotations

import difflib
import json
import re
import sys
import tarfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parents[2] / "tools/modeling_loop"))
import heldout_score as hs  # noqa: E402


def _src(tar: Path) -> dict[str, str]:
    out = {}
    with tarfile.open(tar) as t:
        for m in t.getmembers():
            if m.isfile() and m.name.endswith((".rs", ".md")):
                out[m.name] = t.extractfile(m).read().decode("utf-8", "replace")
    return out


def diff(proj: Path, n: int) -> str:
    rdir = proj / "rounds" / f"r{n:02d}"
    dec = json.loads((rdir / "decision.json").read_text())
    base = proj / "rounds" / dec.get("against", f"r{n - 1:02d}") / "src.tar"
    new_tar = rdir / "src.tar"
    if not new_tar.exists():  # a rejected round: its edits were thrown away, the model.sysml of the round remains
        old = (proj / "rounds" / dec.get("against", "") / "model.sysml").read_text().splitlines()
        new = (rdir / "model.sysml").read_text().splitlines() if (rdir / "model.sysml").exists() else []
        return "\n".join(difflib.unified_diff(old, new, "before.sysml", "round.sysml", lineterm="", n=1))
    a, b = _src(base), _src(new_tar)
    out = []
    for name in sorted(set(a) | set(b)):
        out += difflib.unified_diff(a.get(name, "").splitlines(), b.get(name, "").splitlines(), f"a/{name}", f"b/{name}",
                                    lineterm="", n=1)
    return "\n".join(out)


def record(proj: Path, n: int, heldout: Path) -> dict:
    rdir = proj / "rounds" / f"r{n:02d}"
    ass = rdir / "assessment.md"
    if not ass.exists():
        raise SystemExit(f"write {ass} first (verdict and precision estimate), then record")
    text = ass.read_text()
    verdict = (re.search(r"verdict:\s*(\w+)", text) or [None, ""])[1]
    prec = re.search(r"precision:\s*([\d.]+)", text)
    dec = json.loads((rdir / "decision.json").read_text())
    judge = json.loads((rdir / "judge.json").read_text()) if (rdir / "judge.json").exists() else {}
    model = rdir / "model.sysml" if dec["decision"] != "rejected" else proj / "rounds" / dec["against"] / "model.sysml"
    h = hs.score(model, heldout)
    met = json.loads((rdir / "metrics.json").read_text()) if (rdir / "metrics.json").exists() else {}
    row = {"project": proj.name, "round": n, "decision": dec["decision"], **dec.get("metrics", {}),
           "aspects": met.get("coverage", {}).get("aspect_pct"), "facts_by": met.get("facts"),
           "judge_precision": judge.get("precision"), "judged": judge.get("judged"),
           "disputes_resolved": dec.get("disputes", {}).get("resolved"),
           "heldout": h["recall"], "heldout_by": {k: f"{v['found']}/{v['n']}" for k, v in h["by_kind"].items()},
           "my_verdict": verdict, "my_precision": float(prec.group(1)) if prec else None}
    res = proj / "results.jsonl"
    rows = [json.loads(x) for x in res.read_text().splitlines()] if res.exists() else []
    rows = [r for r in rows if r["round"] != n] + [row]
    res.write_text("".join(json.dumps(r) + "\n" for r in sorted(rows, key=lambda r: r["round"])))
    return row


def table(projs: list[Path]) -> str:
    out = ["| project | round | decision | true values | false | facts | coverage | behaviour | judge precision |"
           " held-out | value / structure / behaviour | my verdict | my precision |",
           "|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for p in projs:
        for line in (p / "results.jsonl").read_text().splitlines():
            r = json.loads(line)
            hb = r.get("heldout_by", {})
            beh = (r.get("aspects") or {}).get("behaviour")
            out.append(f"| {r['project']} | {r['round']} | {r['decision']} | {r.get('verified')} | {r.get('bad')} | "
                       f"{r.get('facts')} | {r.get('coverage')} | {beh} | {r.get('judge_precision')} | {r['heldout']} | "
                       f"{hb.get('value', '-')} / {hb.get('structure', '-')} / {hb.get('behaviour', '-')} | "
                       f"{r.get('my_verdict')} | {r.get('my_precision')} |")
    return "\n".join(out)


def main():
    cmd, *args = sys.argv[1:]
    if cmd == "diff":
        print(diff(Path(args[0]), int(args[1])))
    elif cmd == "record":
        print(json.dumps(record(Path(args[0]), int(args[1]), Path(args[2])), indent=1))
    else:
        print(table([Path(a) for a in args]))


if __name__ == "__main__":
    main()
