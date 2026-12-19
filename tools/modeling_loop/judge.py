"""The attribution judge's batch: facts a round added, each with the passage it cites, for a second reader.

The truth check proves a value is on its cited line; it cannot tell whether the value belongs to the element the
model puts it on ("75 h" is the extended module's stay, not the standard one's). A judge -- another agent that
never sees the modeler's notes -- reads each fact in plain words next to its passage and answers:

  supported      the passage states this, about this element
  wrong_element  the passage states the value, but about another element (say which in the note)
  wrong_value    the passage is about this element and states another value
  not_stated     the passage does not state it
  unclear        cannot tell from the passage

    judge.py prepare PROJ N [--sample 20] [--seed 0]   -> rounds/rNN/judge_batch.md (+ .jsonl)
    judge.py apply PROJ N                              <- rounds/rNN/judge_verdicts.jsonl; disputes.jsonl

Version and option relations (variant_of, selects) are modeling choices the sources do not state as such; they are
not judged (the product matrix and its checks cover them).

`apply` turns wrong_element / wrong_value / not_stated into open disputes, which the next round must fix (change
or retract the fact); ratchet.py counts the ones resolved. The share of `supported` among judged facts is the
loop's estimate of its precision.
"""

from __future__ import annotations

import argparse
import json
import random
import re
import signal
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import ledger as lg  # noqa: E402
import model_index as mi  # noqa: E402

DESIGN = ("variant_of", "selects", "tbd")  # modeling choices, not statements: the product matrix checks them
VERDICTS = ("supported", "wrong_element", "wrong_value", "not_stated", "unclear")
DISPUTE = ("wrong_element", "wrong_value", "not_stated")


def describe(el: dict) -> str:
    """An element's own description, without its Source lines."""
    doc = re.sub(r"Source:.*?(\(line \d+\):\s*\"[^\"]*\")?", " ", el.get("doc", "") or "")
    return " ".join(doc.split())[:240]


def statement(f: dict, els: dict) -> str:
    rel, subj, obj = f["relation"], f["subject"], f["object"]
    words = lambda n: " ".join(gr.camel_words(n))  # noqa: E731
    if rel == "has_value":
        el, _, attr = subj.partition(".")
        return f"{el} has {words(attr)} = {f['value']}"
    return {
        "part_of": f"{obj} contains {subj} ({f.get('usage', '')}{' x ' + f['mult'] if f.get('mult') else ''})",
        "selects": f"{subj} has the option {obj}",
        "variant_of": f"{subj} is a version of {obj}",
        "has_port": f"{subj} exchanges through a {obj}",
        "connects": f"in {subj}, {obj.replace('->', ' connects to ')}",
        "performs": f"{subj} performs {obj}",
        "exhibits": f"{subj} has the states {obj}",
        "has_state": f"{subj} has a state {obj}",
        "transition": f"{subj}: from {obj.replace('->', ' to ')}" + (f" on {f.get('trigger')}" if f.get("trigger") else "")
        + (f" if {f.get('guard')}" if f.get("guard") else ""),
        "precedes": f"in {subj}, {obj.replace('->', ' comes before ')}",
        "satisfies": f"{subj} satisfies {obj}",
        "flows": f"{obj} flows through {subj}",
    }.get(rel, f"{subj} {rel} {obj}")


def _cells(line: str) -> list[str]:
    return [x.strip() for x in gr.prose(line).strip().strip("|").split("|")]


def _json_row(line: str) -> str | None:
    """A table row the wiki stores as JSON (`{"row": 18, "cells": [{"header": "name", "value": ...}]}`) in words."""
    try:
        d = json.loads(line)
    except ValueError:
        return None
    if not isinstance(d, dict) or not isinstance(d.get("cells"), list):
        return None
    cells = "; ".join(f"{c.get('header') or c.get('column')}: {c.get('value')}" for c in d["cells"] if isinstance(c, dict))
    return f"row {d.get('row', '?')} -- {cells}"


def passage(wiki: Path, src: dict, around: int = 2) -> str:
    f = wiki / src["path"]
    if not f.is_file():
        return "(page not found)"
    lines = f.read_text(encoding="utf-8").splitlines()
    n = src.get("found_line") or src["line"]
    head = next((lines[k].lstrip("# ") for k in range(min(n, len(lines)) - 1, -1, -1) if lines[k].startswith("#")), "")
    lo, hi = max(1, n - around), min(len(lines), n + around)
    rows = list(range(lo, hi + 1))
    top = n
    is_row = lambda k: 1 <= k <= len(lines) and lines[k - 1].lstrip().startswith("|")  # noqa: E731
    if is_row(n):  # a table row: show the table's header row too, or the judge cannot tell whose column it is
        top = n
        while is_row(top - 1):
            top -= 1
        if top < lo:
            rows = [top] + rows
    def show(k: int) -> str:
        if k == n and is_row(n) and top < n:  # the cited row's cells with their column headers, never cut
            heads, cells = _cells(lines[top - 1]), _cells(lines[n - 1])
            if len(heads) == len(cells) and len(heads) > 2:
                return f"{cells[0]} -- " + "; ".join(f"{h}: {c}" for h, c in zip(heads[1:], cells[1:]))
            return gr.prose(lines[k - 1])
        text = _json_row(lines[k - 1].strip()) or gr.prose(lines[k - 1])
        return text if k == n else text[:400]  # the cited line whole; the lines around it cut
    body = "\n".join(f"{k:>5}| {show(k)}" for k in rows if lines[k - 1].strip())
    return f"{src['path']} § {head}\n{body}"


BACKLOG_ORDER = {"has_value": 0, "satisfies": 1, "connects": 2, "part_of": 3}


def judged_keys(proj: Path, n: int) -> set[str]:
    """Keys of the facts an earlier round's batch already put before a judge."""
    out = set()
    for d in (proj / "rounds").glob("r[0-9][0-9]"):
        b = d / "judge_batch.jsonl"
        if int(d.name[1:]) < n and b.exists():
            out |= {json.loads(x)["key"] for x in b.read_text().splitlines() if x.strip()}
    return out


def prepare(proj: Path, n: int, sample: int = 20, seed: int = 0) -> list[dict]:
    rdir = proj / "rounds" / f"r{n:02d}"
    cfg = json.loads((proj / "config.json").read_text())
    wiki = Path(cfg["wiki"])
    ix = mi.load(rdir / "model.sysml")
    els = ix["elements"]
    led = lg.read(proj / "ledger.jsonl")
    now = {f["key"]: f for f in lg.facts(ix)}  # a fact's sources as this round's model cites them
    refix = set()
    dp = proj / "disputes.jsonl"
    if dp.exists():
        refix = {json.loads(x)["key"] for x in dp.read_text().splitlines()
                 if x.strip() and json.loads(x).get("status") == "fixed" and json.loads(x).get("fixed_round") == n}
    judged = judged_keys(proj, n)
    fresh = [r for r in led.values() if (r.get("round") == n or r["key"] in refix or r["key"] not in judged)
             and r.get("status", "active") == "active" and r["relation"] not in DESIGN and r["key"] in now]
    sourced = []
    for r in fresh:
        srcs = lg.cited(now.get(r["key"], r), els)
        if srcs:
            sourced.append((r, srcs[:2]))
    rng = random.Random(seed)
    # a fact added back after a retraction is re-judged first, like a fixed dispute
    refix |= {r["key"] for r, _ in sourced if r.get("round") == n and r.get("revived_from") is not None}
    rechecks = [x for x in sourced if x[0]["key"] in refix]
    this = [x for x in sourced if x[0]["key"] not in refix and x[0].get("round") == n]
    backlog = [x for x in sourced if x[0]["key"] not in refix and x[0].get("round") != n]
    rng.shuffle(this)
    rng.shuffle(backlog)
    backlog.sort(key=lambda x: BACKLOG_ORDER.get(x[0]["relation"], len(BACKLOG_ORDER)))  # values first
    # re-checks of fixed disputes, then this round's facts, then facts no earlier batch judged (a round's batch is
    # a sample: without the backlog most facts of a large first model are never read by a judge)
    sourced = rechecks + this + backlog
    n_backlog = sum(1 for x in sourced[:sample] if x in backlog)
    batch = []
    for r, srcs in sourced[:sample]:
        names = {r["subject"].split(".")[0]} | ({r["object"].split("->")[0]} if r["object"] else set())
        said = statement(r, els)
        if r.get("revived_from") is not None and r.get("round") == n:
            said += (f" (added back: retracted in round {r['revived_from']}: {r.get('retract_reason', '')}."
                     " Supported only if the passage states it despite that reason.)")
        batch.append({"id": r["id"], "key": r["key"], "statement": said,
                      "sources": [{"path": x["path"], "line": x["line"]} for x in srcs],
                      "elements": {k: describe(els[k]) for k in names if k in els},
                      "passages": [passage(wiki, s) for s in srcs]})
    (rdir / "judge_batch.jsonl").write_text("".join(json.dumps(b) + "\n" for b in batch))
    md = [f"# Judge batch, round {n}: {len(batch)} of {len(sourced)} unjudged sourced facts "
          f"({n_backlog} from the backlog of earlier rounds)\n",
          "For each fact: does the passage state it, about this element? Answer one line of JSON per fact in "
          f"`{rdir / 'judge_verdicts.jsonl'}`:\n",
          '    {"id": "<id>", "verdict": "supported|wrong_element|wrong_value|not_stated|unclear", "note": "<why>"}\n']
    for b in batch:
        md.append(f"## [{b['id']}] {b['statement']}\n")
        for k, d in b["elements"].items():
            if d:
                md.append(f"- {k}: {d}")
        for p in b["passages"]:
            md.append("\n```\n" + p + "\n```")
        md.append("")
    (rdir / "judge_batch.md").write_text("\n".join(md))
    return batch


def apply(proj: Path, n: int) -> dict:
    rdir = proj / "rounds" / f"r{n:02d}"
    batch = {b["id"]: b for b in map(json.loads, (rdir / "judge_batch.jsonl").read_text().splitlines()) if b}
    verdicts = [json.loads(x) for x in (rdir / "judge_verdicts.jsonl").read_text().splitlines() if x.strip()]
    counts = dict.fromkeys(VERDICTS, 0)
    new = []
    for v in verdicts:
        if v.get("id") not in batch or v.get("verdict") not in VERDICTS:
            continue
        if batch[v["id"]]["key"].split("|")[0] in DESIGN:
            continue  # judged before design relations were left out of batches
        counts[v["verdict"]] += 1
        if v["verdict"] in DISPUTE:
            b = batch[v["id"]]
            new.append({"key": b["key"], "id": b["id"], "statement": b["statement"], "verdict": v["verdict"],
                        "sources": b.get("sources", []),
                        "note": v.get("note", ""), "round": n, "status": "open"})
    if new:
        with (proj / "disputes.jsonl").open("a", encoding="utf-8") as fh:
            for d in new:
                fh.write(json.dumps(d) + "\n")
    judged = sum(counts[k] for k in VERDICTS if k != "unclear")
    res = {"round": n, "judged": sum(counts.values()), "counts": counts,
           "precision": round(counts["supported"] / judged, 3) if judged else None, "disputes": len(new),
           # precision leaves `unclear` out: a high share means the batch's passages are too short to judge by
           "unclear_share": round(counts["unclear"] / sum(counts.values()), 3) if sum(counts.values()) else None}
    (rdir / "judge.json").write_text(json.dumps(res, indent=1))
    return res


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("proj", type=Path)
    p.add_argument("n", type=int)
    p.add_argument("--sample", type=int, default=20)
    p.add_argument("--seed", type=int, default=0)
    a2 = sub.add_parser("apply")
    a2.add_argument("proj", type=Path)
    a2.add_argument("n", type=int)
    a = ap.parse_args()
    if a.cmd == "prepare":
        b = prepare(a.proj, a.n, a.sample, a.seed)
        print(f"{len(b)} facts -> {a.proj}/rounds/r{a.n:02d}/judge_batch.md")
    else:
        print(json.dumps(apply(a.proj, a.n), indent=1))


if __name__ == "__main__":
    main()
