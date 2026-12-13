#!/usr/bin/env python3
"""Score the gap report against the misses we already know from the scored loop runs (no model calls).

Usage: eval_gaps.py [--runs ap_dm1 ...] [--top 30] [--models DIR] [--logs DIR] [--wiki DIR] [--json OUT]

A known miss is something the run's model lacks that the scorer checks:
  Apollo  the J-class hardware check_key.py looks for on MissionJ: the extended LM, the rover, the SIM bay
  OreSat  each of compare.py's eight golden values that the run's code lacks
A miss is *caught* when a gap in the report's top N names it: its text, evidence passage or section heading
matches the miss's pattern. Recall = caught / known misses. The top N is also counted by kind, and the
precision of the top N is left to a hand check (see README.md): a gap can be real without being a scored miss.
"""
import argparse
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "tools" / "modeling_loop"))
sys.path.insert(0, str(HERE.parent / "product_line_apollo"))
sys.path.insert(0, str(HERE.parent / "product_line_oresat"))
import gap_report  # noqa: E402

APOLLO_MISS = {  # check_key HW name -> what text about it looks like
    "J-class LM": r"extended lunar module|\bELM\b|J-class|extended (?:stay|LM)",
    "LRV": r"lunar roving vehicle|lunar rover|\bLRV\b|moon buggy",
    "SIM bay": r"\bSIM bay|scientific instrument module|\bSIM\b",
}
ORESAT_MISS = {  # compare.py fact -> passage pattern
    "oresat0_orbit_525km": r"\b525\s*km",
    "oresat0_5_orbit_510km": r"\b510\s*km",
    "battery_37_38wh": r"\b3[78](?:\.\d)?\s*Wh",
    "battery_7_2v": r"\b7\.2\s*V\b",
    "solar_2w": r"\b2(?:\.0)?\s*(?:W\b|watts)",
    "solar_cell_30pct": r"\b30(?:\.\d)?\s*%|30 percent",
    "c3_16gb": r"\b16\s*GB",
    "processor_mcxn": r"MCX",
}


def apollo_misses(sysml: Path, rsysdsl: str) -> list[str]:
    import check_key
    matrix = check_key.run([rsysdsl, "product-matrix", "--format", "json", "--files", str(sysml)])
    if "MissionJ" not in matrix.get("products", []):
        return list(APOLLO_MISS)
    hw = check_key.hardware(matrix, "MissionJ")
    return [h for h in APOLLO_MISS if h not in hw]


def oresat_misses(crate: Path) -> list[str]:
    import compare
    facts = compare.values(compare.src_of(crate))["facts"]
    return [f for f, ok in facts.items() if not ok]


def gap_text(g: dict) -> str:
    """What a gap points the modeler at: its subject, and the passage to read, except under an open TBD, whose
    passages are candidates for that TBD's value and do not point at anything else."""
    ev = [] if g["kind"] == "open_tbd" else g["evidence"]
    return " ".join([g["what"], g["element"]] + [f'{e["heading"]} {e["text"]}' for e in ev])


def score_run(run: str, a) -> dict:
    corpus = "apollo" if run.startswith("ap_") else "oresat"
    crate = a.models / run
    sysml = crate / "model.sysml"
    misses = apollo_misses(sysml, a.rsysdsl) if corpus == "apollo" else oresat_misses(crate)
    pats = APOLLO_MISS if corpus == "apollo" else ORESAT_MISS
    gaps = gap_report.report(sysml, a.wiki / corpus / corpus, [a.logs / run / "transcript.jsonl"])
    top = gaps[:a.top]
    caught = {}
    for m in misses:
        hit = next((i + 1 for i, g in enumerate(top) if re.search(pats[m], gap_text(g), re.I)), None)
        anywhere = next((i + 1 for i, g in enumerate(gaps) if re.search(pats[m], gap_text(g), re.I)), None)
        caught[m] = {"rank": hit, "rank_anywhere": anywhere,
                     "kind": top[hit - 1]["kind"] if hit else (gaps[anywhere - 1]["kind"] if anywhere else None)}
    kinds = {}
    for g in top:
        kinds[g["kind"]] = kinds.get(g["kind"], 0) + 1
    return {"run": run, "misses": len(misses), "caught": sum(1 for v in caught.values() if v["rank"]),
            "detail": caught, "top_kinds": kinds, "gaps": len(gaps)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", nargs="*", default=[f"ap_dm{i}" for i in range(1, 6)] + [f"ap_wk{i}" for i in range(1, 6)]
                    + ["ap_wr1", "ap_wr2"] + [f"os_dm{i}" for i in range(1, 4)] + [f"os_wk{i}" for i in range(1, 4)])
    ap.add_argument("--top", type=int, default=30)
    ap.add_argument("--models", type=Path, default=Path("/home/user/work/models"))
    ap.add_argument("--logs", type=Path, default=Path("/home/user/work/runs"))
    ap.add_argument("--wiki", type=Path, default=Path("/home/user/work/wiki"))
    ap.add_argument("--rsysdsl", default=str(HERE.parents[2] / "target" / "release" / "rsysdsl"))
    ap.add_argument("--json", type=Path)
    a = ap.parse_args()
    rows = [score_run(r, a) for r in a.runs]
    print(f"| run | known misses | caught in top {a.top} | where (rank, kind; rank in the whole list) | top {a.top} by kind |")
    print("|---|---|---|---|---|")
    for r in rows:
        where = "; ".join(f"{m}: {d['rank'] or '-'} {d['kind'] or ''} ({d['rank_anywhere'] or 'not listed'})"
                          for m, d in r["detail"].items()) or "-"
        print(f"| {r['run']} | {r['misses']} | {r['caught']} | {where} | "
              + ", ".join(f"{k} {v}" for k, v in r["top_kinds"].items()) + " |")
    tm, tc = sum(r["misses"] for r in rows), sum(r["caught"] for r in rows)
    print(f"\nrecall in top {a.top}: {tc}/{tm}" + (f" = {tc / tm:.0%}" if tm else ""))
    if a.json:
        a.json.write_text("\n".join(json.dumps(r) for r in rows) + "\n")


if __name__ == "__main__":
    main()
