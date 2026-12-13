#!/usr/bin/env python3
"""Score a model against a held-out fact set (BRIEF_HELDOUT.md): recall by kind, and where each fact was found.

A fact is found when:
  value      an attribute holds the value (as written or after a unit conversion, truth.py's rules) on an element
             (or attribute) whose names cover one of the fact's subject or attribute names
             -- `value_elsewhere` when the number is on an element the fact does not name
  structure  `has`: an element named like the subject has (in its lineage, or through a selected feature) a part
             named like an object; `lacks`: a product named like the subject has no such part; `variant_of`: a
             variant relation between the two
  behaviour  a behaviour fact of the model (state, transition, succession, performs, connection, flow) whose
             names cover the subject or an object, and, for an order or a transition, both ends

Names match on letters and digits only, either containing the other (`C3` in `C3Card`, `star tracker` in
`StarTrackerCard`), against element names and the first sentence of each element's doc. Heuristic by design:
the per-round report lists every match so a reader can check it.

    heldout_score.py MODEL.sysml HELDOUT.jsonl [--json] [--show]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/modeling_loop"))
import coverage as cv  # noqa: E402
import ledger as lg  # noqa: E402
import model_index as mi  # noqa: E402
import truth as tr  # noqa: E402


def compact(s: str) -> str:
    return re.sub(r"[^a-z0-9]", "", str(s).lower())


def _within(a: str, t: str) -> bool:
    """`a` in `t`, not as the front of a longer number (`oresat0` is not in `oresat05`)."""
    return bool(re.search(rf"(?<!\d){re.escape(a)}" + (r"(?!\d)" if a[-1:].isdigit() else ""), t))


def covers(alias: str, text: str) -> bool:
    a, t = compact(alias), compact(text)
    return len(a) >= 2 and (_within(a, t) or (len(t) >= 4 and _within(t, a)))


GENERIC = {"system", "subsystem", "assembly", "unit", "the", "a", "an"}


def _core(alias: str) -> str:
    """An alias without its generic words: a value the model keeps on the parent part, named after the sub-part
    (`LunarModule.descentPropulsionThrust` for "the descent propulsion system has a thrust of ...")."""
    words = [w for w in re.findall(r"[A-Za-z0-9]+", alias) if w.lower() not in GENERIC]
    return " ".join(words) if len(words) >= 2 else ""


DIMS = {
    "mass": r"^(kg|g|t|lb|lbs|ton|tons|tonnes?|pounds?|kilograms?)$",
    "length": r"^(m|km|cm|mm|ft|feet|in|inch|inches|mi|miles?|nmi|meters?|metres?|u)$",
    "time": r"^(s|sec|seconds?|min|minutes?|h|hr|hours?|days?|d|weeks?|years?)$",
    "power": r"^(w|kw|mw|watts?|watts/module)$",
    "energy": r"^(j|kj|wh|kwh)$",
    "frequency": r"^(hz|khz|mhz|ghz)$",
    "force": r"^(n|kn|mn|lbf|lbf/stage)$",
    "speed": r"^(m/s|km/h|mph|mi/h|ft/s|km/s)$",
    "data": r"^(b|kb|mb|gb|tb|bytes?)$",
    "voltage": r"^(v|kv|mv)$",
    "charge": r"^(ah|mah|a\*h|c)$",
}


def dim(unit: str) -> str:
    u = re.sub(r"[\[\]\s]", "", str(unit or "").lower())
    return next((d for d, p in DIMS.items() if re.match(p, u)), "")


SI = {"lb": 0.45359237, "lbs": 0.45359237, "pounds": 0.45359237, "kg": 1, "g": 1e-3, "t": 1000, "tonnes": 1000,
      "ft": 0.3048, "feet": 0.3048, "in": 0.0254, "inch": 0.0254, "inches": 0.0254, "mi": 1609.344,
      "miles": 1609.344, "nmi": 1852, "km": 1000, "m": 1, "cm": 0.01, "mm": 1e-3, "lbf": 4.4482216, "n": 1,
      "kn": 1000, "mn": 1e6, "s": 1, "sec": 1, "seconds": 1, "second": 1, "min": 60, "minutes": 60, "h": 3600,
      "hr": 3600, "hours": 3600, "hour": 3600, "day": 86400, "days": 86400, "week": 604800, "weeks": 604800,
      "mph": 0.44704, "mi/h": 0.44704, "m/s": 1, "km/h": 1 / 3.6, "w": 1, "watts": 1, "watt": 1, "kw": 1000,
      "watts/module": 1, "wh": 3600, "j": 1, "kj": 1000, "hz": 1, "khz": 1e3, "mhz": 1e6, "ghz": 1e9, "psi": 6894.757,
      "pa": 1, "ft3": 0.028316846592, "ft^3": 0.028316846592, "m3": 1, "m^3": 1, "%": 0.01, "percent": 0.01,
      "gb": 1, "mb": 1e-3, "v": 1, "a": 1, "ah": 3600, "a*h": 3600, "u": 1, "": 1}


def si(v: float, unit: str) -> float | None:
    u = re.sub(r"[\[\]\s]", "", str(unit or "").lower())
    f = SI.get(u)
    return v * f if f is not None else None


def model_unit(value: str) -> str:
    m = re.search(r"\[([^\]]+)\]|\*\s*([A-Za-z_]+)", value)
    return (m.group(1) or m.group(2) or "") if m else ""


class Index:
    def __init__(self, model: Path):
        self.ix = mi.load(model)
        self.els = self.ix["elements"]
        self.m = cv.Model(self.ix)
        self.facts = lg.facts(self.ix)
        self.label = {n: n + " " + re.split(r"(?<=[.!?])\s", re.sub(r"Source:.*", "", e.get("doc", "") or ""))[0]
                      for n, e in self.els.items()}

    def named(self, aliases: list[str]) -> list[str]:
        return [n for n, lab in self.label.items() if any(covers(a, n) or covers(a, lab) for a in aliases)]

    def parts_of(self, name: str) -> set[str]:
        out, todo, seen = set(), [name], set()
        while todo:
            n = todo.pop()
            if n in seen or n not in self.els:
                continue
            seen.add(n)
            for e in self.m.lineage(n):
                for _, t, _ in e["parts"]:
                    b = self.m.base(t)
                    out.add(b)
                    todo.append(b)
                todo += [self.m.base(s) for s in e["supers"]]
        return out


def score_value(ix: Index, f: dict) -> tuple[str, str]:
    if f.get("value") is None:
        return "missing", ""
    want = float(f["value"])
    names = list(f.get("subject", [])) + list(f.get("attribute", []))
    hits = []
    for fact in ix.facts:
        if fact["relation"] != "has_value":
            continue
        v = tr.value_number(fact["value"])
        if v is None:
            continue
        mu = model_unit(fact["value"])
        a, b = si(want, f.get("unit")), si(v, mu)
        if a is None or b is None:
            if not tr.close(v, want, 0.01):
                continue
        elif not tr.close(b, a, 0.01):
            continue
        fd, md = dim(f.get("unit")), dim(mu)
        if fd and md and fd != md:
            continue
        el, _, attr = fact["subject"].partition(".")
        if not fd:  # a count: the attribute must say what is counted
            words = {w for x in f.get("attribute", []) for w in re.findall(r"[a-z]{3,}", x.lower())}
            if not words & set(lg.gr.camel_words(attr)) and not any(covers(x, attr) for x in f.get("attribute", [])):
                continue
        where = ix.label.get(el, el) + " " + " ".join(lg.gr.camel_words(attr))
        subj_ok = any(covers(a, where) or covers(_core(a), where) for a in f.get("subject", []))
        hits.append(("found" if subj_ok else "value_elsewhere", f"{fact['subject']} = {fact['value']}"))
    if not dim(f.get("unit")):  # a count can be a multiplicity: `part wheels[4] : Wheel`
        named = set(ix.named(f.get("subject", [])))
        for fact in ix.facts:
            if fact["relation"] == "part_of" and str(fact.get("mult", "")).strip() == f"{want:g}" and (
                    fact["subject"] in named or any(covers(a, " ".join(lg.gr.camel_words(fact.get("usage", ""))))
                                                    for a in f.get("subject", []))):
                hits.append(("found", f"{fact['object']}.{fact.get('usage', '')}[{fact['mult']}] : {fact['subject']}"))
    hits.sort(key=lambda h: h[0] != "found")
    return hits[0] if hits else ("missing", "")


def score_structure(ix: Index, f: dict) -> tuple[str, str]:
    subj = ix.named(f.get("subject", []))
    objs = f.get("object", [])
    if f.get("relation") == "variant_of":
        for fact in ix.facts:
            if fact["relation"] in ("variant_of", "selects") and any(covers(a, fact["subject"]) or covers(a, fact["object"])
                                                                     for a in f.get("subject", []) + objs):
                return "found", f"{fact['subject']} {fact['relation']} {fact['object']}"
        return "missing", ""
    want = [o for o in objs]
    for s in subj:
        parts = ix.parts_of(s)
        got = [o for o in want if any(covers(o, ix.label.get(p, p)) for p in parts)]
        if f.get("relation") == "lacks":
            modeled_somewhere = ix.named(want)
            if not got and parts and modeled_somewhere and ix.els[s].get("role") in ("product", "feature", ""):
                return "found", f"{s} has none of {want} (modeled as {modeled_somewhere[0]})"
            continue
        if got:
            return ("found" if len(got) == len(want) else "partial"), f"{s} has {got}"
    return "missing", ""


BEHAVIOUR = ("performs", "exhibits", "has_state", "transition", "precedes", "connects", "flows", "has_port")


def score_behaviour(ix: Index, f: dict) -> tuple[str, str]:
    subj, objs = f.get("subject", []), f.get("object", [])
    best = ("missing", "")
    for fact in ix.facts:
        if fact["relation"] not in BEHAVIOUR:
            continue
        text = " ".join([fact["subject"], fact["object"], fact.get("trigger", ""),
                         ix.label.get(fact["subject"], ""), ix.label.get(fact["object"].split("->")[0], "")])
        s_ok = any(covers(a, text) for a in subj)
        o_ok = [o for o in objs if covers(o, text)]
        need_both = f.get("relation") in ("precedes", "transition", "flows_to", "controls", "triggers")
        if s_ok and (o_ok or not need_both):
            return "found", f"{fact['relation']} {fact['subject']} {fact['object']}"
        if (s_ok or o_ok) and fact["relation"] in BEHAVIOUR[:5]:
            best = ("partial", f"{fact['relation']} {fact['subject']} {fact['object']}")
    return best


def score(model: Path, heldout: Path) -> dict:
    ix = Index(model)
    rows = []
    for line in heldout.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        f = json.loads(line)
        if f.get("exclude"):
            continue
        fn = {"value": score_value, "structure": score_structure, "behaviour": score_behaviour}[f["kind"]]
        st, how = fn(ix, f)
        rows.append({"id": f["id"], "kind": f["kind"], "status": st, "how": how, "statement": f["statement"]})
    by = {}
    for r in rows:
        k = by.setdefault(r["kind"], {"n": 0, "found": 0, "partial": 0, "value_elsewhere": 0, "missing": 0})
        k["n"] += 1
        k[r["status"]] += 1
    rec = {k: round(v["found"] / v["n"], 3) for k, v in by.items()}
    total = sum(v["n"] for v in by.values())
    return {"recall": round(sum(v["found"] for v in by.values()) / total, 3) if total else None,
            "by_kind": by, "recall_by_kind": rec, "rows": rows}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("heldout", type=Path)
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--show", action="store_true")
    a = ap.parse_args()
    s = score(a.model, a.heldout)
    if a.json:
        print(json.dumps(s, indent=1))
        return
    print(f"held-out recall {s['recall']:.0%}: " + ", ".join(
        f"{k} {v['found']}/{v['n']}" + (f" (+{v['partial']} partial)" if v["partial"] else "")
        + (f" ({v['value_elsewhere']} on another element)" if v["value_elsewhere"] else "")
        for k, v in s["by_kind"].items()))
    if a.show:
        for r in s["rows"]:
            print(f"  {r['status']:<15} {r['id']} {r['statement'][:80]}  <- {r['how'][:80]}")


if __name__ == "__main__":
    main()
