"""The reviewer step: disputes the modeler and the judge cannot settle between them, and the reviewer's ruling.

A dispute needs a reviewer when the round loop keeps meeting it:

  redisputed   the judge disputed the fact again after a round fixed it (a fix the judge does not accept)
  stale        open for `--rounds` rounds or more (default 2): the modeler keeps deferring it

A ruling closes the question for the loop:

  overrule     the fact stands (a fair reading of its passage); the dispute is closed as `overruled`
  uphold       the judge is right; the dispute stays open, marked `upheld`, and is not listed again: the modeler
               must fix the fact or retract it

    review.py list PROJ [--round N] [--rounds 2]
    review.py rule PROJ --id ID --ruling overrule|uphold --note TEXT --round N

`PROJ/disputes.jsonl` holds one record per dispute (a key disputed again gets a new record); a ruling rewrites the
record in place. Domain-free.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path


def read(proj: Path) -> list[dict]:
    p = proj / "disputes.jsonl"
    return [json.loads(x) for x in p.read_text().splitlines() if x.strip()] if p.exists() else []


def write(proj: Path, rows: list[dict]) -> None:
    (proj / "disputes.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))


def last_round(proj: Path) -> int:
    rounds = [int(p.name[1:]) for p in (proj / "rounds").glob("r[0-9]*") if p.name[1:].isdigit()]
    return max(rounds, default=0)


def pending(proj: Path, rnd: int | None = None, rounds: int = 2) -> list[dict]:
    """Open, unreviewed disputes the loop keeps meeting, each with why."""
    rows = read(proj)
    rnd = last_round(proj) if rnd is None else rnd
    out = []
    for r in rows:
        if r.get("status", "open") != "open" or r.get("review"):
            continue
        earlier = [x for x in rows if x["key"] == r["key"] and x is not r and x.get("status") == "fixed"]
        why = []
        if earlier:
            why.append(f"redisputed: fixed in round {earlier[-1].get('fixed_round')}, disputed again")
        if rnd - int(r.get("round", rnd)) >= rounds:
            why.append(f"stale: open since round {r.get('round')}")
        if why:
            out.append(dict(r, why=why))
    return out


def rule(proj: Path, did: str, ruling: str, note: str, rnd: int) -> dict:
    rows = read(proj)
    hit = [r for r in rows if r["id"] == did and r.get("status", "open") == "open"]
    if not hit:
        raise SystemExit(f"no open dispute {did} in {proj / 'disputes.jsonl'}")
    r = hit[-1]
    r.update(review=ruling, review_note=note, reviewed_round=rnd)
    if ruling == "overrule":
        r["status"] = "overruled"
    write(proj, rows)
    return r


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    ls = sub.add_parser("list")
    ls.add_argument("proj", type=Path)
    ls.add_argument("--round", type=int)
    ls.add_argument("--rounds", type=int, default=2)
    ls.add_argument("--json", action="store_true")
    ru = sub.add_parser("rule")
    ru.add_argument("proj", type=Path)
    ru.add_argument("--id", required=True)
    ru.add_argument("--ruling", choices=("overrule", "uphold"), required=True)
    ru.add_argument("--note", required=True)
    ru.add_argument("--round", type=int, required=True)
    a = ap.parse_args()
    if a.cmd == "rule":
        print(json.dumps(rule(a.proj, a.id, a.ruling, a.note, a.round), indent=1))
        return
    rows = pending(a.proj, a.round, a.rounds)
    if a.json:
        print(json.dumps(rows, indent=1))
        return
    print(f"{len(rows)} disputes for the reviewer")
    for r in rows:
        print(f"[{r['id']}] {r.get('statement', r['key'])}  ({r.get('verdict')}; {'; '.join(r['why'])})\n"
              f"    judge: {r.get('note', '')}\n"
              f"    sources: {', '.join(f'{s['path']} (line {s['line']})' for s in r.get('sources', []))}")


if __name__ == "__main__":
    main()
