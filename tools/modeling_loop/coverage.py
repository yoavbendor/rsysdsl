"""Coverage of a model against a domain-free question catalogue.

The catalogue asks what the modeling language lets a model say about each kind of element, nothing about what a
model is about: a part is part of something, is made of something, has values, ports, connections, functions,
states and requirements; an action has inputs and outputs, a performer and an order; a state machine has states,
transitions and triggers; a requirement is satisfied and verified; a product has what sets it apart and what it
is for. Each (element, question) is

  filled   the model answers it
  tbd      the model says the sources leave it open (a TBD with a reason)
  open     the model says nothing

Coverage of an aspect = (filled + tbd) / asked. A project chooses a weighting over aspects (a profile), never its
own questions. `open` is not an error: a leaf part is made of nothing; the report shows where a model is silent,
the loop decides what to ask the sources.

    coverage.py MODEL.sysml [--profile balanced|architecture|behaviour] [--json] [--open 20]
"""

from __future__ import annotations

import argparse
import json
import re
import signal
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import model_index as mi  # noqa: E402

ASPECTS = ("structure", "values", "interfaces", "behaviour", "requirements", "product_line")
PROFILES = {
    "balanced": dict.fromkeys(ASPECTS, 1.0),
    "architecture": {"structure": 2, "values": 1, "interfaces": 2, "behaviour": 0.5, "requirements": 1,
                     "product_line": 1},
    "behaviour": {"structure": 1, "values": 0.5, "interfaces": 1, "behaviour": 3, "requirements": 1,
                  "product_line": 0.5},
}
# a TBD reason that names one of these words answers that question "tbd"
TBD_WORDS = {
    "decomposition": r"\bpart|made of|consist|component",
    "interfaces": r"\bport|interface|connect|signal|flow",
    "connections": r"\bconnect|wired|link|flow",
    "functions": r"\baction|function|perform|operat|sequence",
    "states": r"\bstate|mode|phase|transition",
    "requirements": r"\brequirement|shall",
}

# a TBD decision (harvest.py decide, gap_decisions.jsonl) whose text names one of these words decides that question
DECIDE_WORDS = TBD_WORDS | {
    "decomposition": r"made of|consist|component|its parts|sub-?parts",  # not a bare "part": "which part does X"
    "states": r"\bmodes?\b|state machine|transitions?\b|\bphases?\b|(?:its|which|what) states",  # not "the wiki states"
    "action_io": r"\binput|output|takes? in|gives? out|param",
    "performer": r"\bperform|which part|who\b",
    "order": r"\border|before|after|sequence",
    "port_flow": r"\bflow|item|carr|signal",
}


def tbd_decisions(rows: list[dict]) -> list[dict]:
    """The TBD decisions still standing: each id's latest record, when that is a `tbd` (not reopened since)."""
    last = {}
    for r in rows:
        last[r.get("id") or id(r)] = r
    return [r for r in last.values() if r.get("decision") == "tbd"]


def decided(name: str, qid: str, decisions: list[dict]) -> str | None:
    """The id of a TBD decision about this element's question: filed under the element, or naming it in its item."""
    for d in decisions:
        text = str(d.get("item") or "")  # what was looked for; the note is commentary ("r18 retracted the link")
        names_it = d.get("element", "").split(".")[0] == name or re.search(rf"\b{re.escape(name)}\b", text)
        if names_it and qid in DECIDE_WORDS and re.search(DECIDE_WORDS[qid], text, re.I):
            return d.get("id") or "?"
    return None


class Model:
    def __init__(self, ix: dict):
        self.ix = ix
        self.els = ix["elements"]
        self.used_as_part = defaultdict(set)      # type -> owners that have a part of it
        self.connected = set()                    # types that are an end of a connection
        self.performers = defaultdict(set)        # action def -> parts that perform it
        self.exhibitors = defaultdict(set)        # state def -> parts that exhibit it / that it targets
        self.satisfiers = defaultdict(set)
        self.verifiers = defaultdict(set)
        self.port_items = set()
        self.in_succession = set()
        for name, el in self.els.items():
            usage_type = {u: t for u, t, _ in el["parts"]}
            for _, t, _ in el["parts"]:
                self.used_as_part[self.base(t)].add(name)
            for a, b, _ in el["connects"]:
                for end in (a, b):
                    t = usage_type.get(end.split(".")[0])
                    self.connected.add(self.base(t) if t else name)
            for a in el["performs"]:
                self.performers[self.base(a)].add(name)
            for _, t in el["actions"]:
                if t:
                    self.performers[self.base(t)].add(name)
            for s in el["exhibits"]:
                self.exhibitors[self.base(s)].add(name)
            for kind, _, t in el["refs"]:
                if el["kind"] == "state" and kind == "part" and t:
                    self.exhibitors[name].add(self.base(t))
            for r in el["satisfies"]:
                self.satisfiers[self.base(r)].add(name)
            for r in el["verifies"]:
                self.verifiers[self.base(r)].add(name)
            if el["kind"] == "port":
                self.port_items |= {self.base(t) for _, t in el["items"]}
            for a, b in el["successions"]:
                self.in_succession |= {a, b}
        for st, targets in list(self.exhibitors.items()):  # a state machine targeting a part: that part has states
            for t in targets:
                self.exhibitors.setdefault("@" + t, set()).add(st)

    @staticmethod
    def base(t: str) -> str:
        return (t or "").lstrip("~").split("::")[-1]

    def lineage(self, name: str) -> list[dict]:
        """The element and its supers, nearest first."""
        out, todo, seen = [], [name], set()
        while todo:
            n = self.base(todo.pop(0))
            if n in seen or n not in self.els:
                continue
            seen.add(n)
            out.append(self.els[n])
            todo += self.els[n]["supers"]
        return out

    def has(self, name: str, key: str) -> bool:
        return any(e[key] for e in self.lineage(name))

    def names(self, name: str) -> set[str]:
        return {e["name"] for e in self.lineage(name)}


def classify(el: dict) -> str:
    if el["kind"] == "part":
        return {"product": "product", "feature": "pl_container", "core": "pl_container"}.get(el["role"], "part")
    return el["kind"]


def _values(m: Model, name: str) -> str:
    attrs = [a for e in m.lineage(name) for a in e["attrs"].values()]
    if any(a["value"] for a in attrs):
        return "filled"
    return "tbd" if any(a.get("tbd") for a in attrs) else "open"


def _yes(b: bool) -> str:
    return "filled" if b else "open"


# question id -> (element classes it applies to, aspect, question, answer(m, name) -> filled/open/tbd)
CATALOGUE = {
    "context": (("part",), "structure", "What is it part of?",
                lambda m, n: _yes(bool(m.names(n) & set(m.used_as_part)) or any(
                    m.used_as_part.get(x) for x in m.names(n)))),
    "decomposition": (("part", "product"), "structure", "What is it made of?",
                      lambda m, n: _yes(m.has(n, "parts"))),
    "values": (("part", "product", "item"), "values", "What values do the sources state for it?", _values),
    "interfaces": (("part",), "interfaces", "Through which ports does it exchange what?",
                   lambda m, n: _yes(m.has(n, "ports"))),
    "connections": (("part",), "interfaces", "What is it connected to?",
                    lambda m, n: _yes(bool(m.names(n) & m.connected))),
    "functions": (("part", "product"), "behaviour", "What does it do (actions it performs)?",
                  lambda m, n: _yes(m.has(n, "performs") or any(e["actions"] for e in m.lineage(n)))),
    "states": (("part", "product"), "behaviour", "What states or modes does it have, and what moves it between them?",
               lambda m, n: _yes(m.has(n, "exhibits") or any(("@" + x) in m.exhibitors for x in m.names(n)))),
    "requirements": (("part", "product"), "requirements", "Which requirements does it satisfy?",
                     lambda m, n: _yes(m.has(n, "satisfies"))),
    "sets_apart": (("product",), "product_line", "What sets it apart from the other products?",
                   lambda m, n: _yes(len(m.els[n]["supers"]) > 1 or bool(m.els[n]["attrs"]))),
    "purpose": (("product",), "product_line", "What is it for (its use, mission, duty)?",
                lambda m, n: _values(m, n)),
    "action_io": (("action",), "behaviour", "What are its inputs and outputs?",
                  lambda m, n: _yes(m.has(n, "params"))),
    "performer": (("action",), "behaviour", "Who performs it?", lambda m, n: _yes(bool(m.performers.get(n)))),
    "order": (("action",), "behaviour", "What comes before and after it (or inside it, in which order)?",
              lambda m, n: _yes(m.has(n, "successions") or n in m.in_succession)),
    "state_set": (("state",), "behaviour", "Which states?", lambda m, n: _yes(len(m.els[n]["states"]) >= 2)),
    "transitions": (("state",), "behaviour", "Which transitions between them?",
                    lambda m, n: _yes(bool(m.els[n]["transitions"]))),
    "triggers": (("state",), "behaviour", "What triggers each transition?",
                 lambda m, n: _yes(bool(m.els[n]["transitions"]) and all(t["trigger"] or t["guard"]
                                                                       for t in m.els[n]["transitions"]))),
    "state_owner": (("state",), "behaviour", "Whose states are they?", lambda m, n: _yes(bool(m.exhibitors.get(n)))),
    "satisfied_by": (("requirement",), "requirements", "What satisfies it?",
                     lambda m, n: _yes(bool(m.satisfiers.get(n)))),
    "verified_by": (("requirement",), "requirements", "How is it verified?",
                    lambda m, n: _yes(bool(m.verifiers.get(n)))),
    "port_flow": (("port",), "interfaces", "What flows through it?", lambda m, n: _yes(m.has(n, "items"))),
}


def coverage(ix: dict, profile: str = "balanced", decisions: list[dict] | None = None) -> dict:
    """`decisions`: gap_decisions.jsonl rows. An open question a standing TBD decision answers is marked `decided`
    and left out of the open list; the score does not change (it measures the model, and the TBD is not in it)."""
    m = Model(ix)
    standing = tbd_decisions(decisions or [])
    rows = []
    for name, el in m.els.items():
        if el.get("abstract") and classify(el) == "part":
            continue  # a base answers through its concrete elements (inherited)
        cls = classify(el)
        for qid, (classes, aspect, text, answer) in CATALOGUE.items():
            if cls not in classes:
                continue
            state = answer(m, name)
            tbd = el.get("tbd", "") or ""
            if state == "open" and qid in TBD_WORDS and re.search(TBD_WORDS[qid], tbd, re.I):
                state = "tbd"
            row = {"element": name, "class": cls, "question": qid, "aspect": aspect, "state": state}
            if state == "open" and standing and (dec := decided(name, qid, standing)):
                row["decided"] = dec
            rows.append(row)
    by = {a: {"filled": 0, "tbd": 0, "open": 0} for a in ASPECTS}
    byq = defaultdict(lambda: {"filled": 0, "tbd": 0, "open": 0})
    for r in rows:
        by[r["aspect"]][r["state"]] += 1
        byq[r["question"]][r["state"]] += 1
    pct = {a: _pct(v) for a, v in by.items()}
    w = PROFILES[profile]
    asked = [a for a in ASPECTS if sum(by[a].values())]
    # an aspect the model never gives a chance to be asked (no actions, no states) counts as 0, not as skipped
    score = sum(w[a] * (pct[a] if pct[a] is not None else 0.0) for a in ASPECTS) / sum(w.values())
    kinds = defaultdict(int)
    for el in m.els.values():
        kinds[classify(el)] += 1
    return {"profile": profile, "score": round(score, 3), "aspects": by, "aspect_pct": pct, "asked_aspects": asked,
            "questions": dict(byq), "kinds": dict(kinds), "rows": rows}


def _pct(v: dict) -> float | None:
    n = sum(v.values())
    return round((v["filled"] + v["tbd"]) / n, 3) if n else None


def markdown(cov: dict, n_open: int = 20) -> str:
    out = [f"Coverage ({cov['profile']}): **{cov['score']:.0%}**  ·  elements: "
           + ", ".join(f"{k} {v}" for k, v in sorted(cov["kinds"].items())), "",
           "| Aspect | asked | filled | tbd | open | covered |", "|---|---|---|---|---|---|"]
    for a in ASPECTS:
        v = cov["aspects"][a]
        p = cov["aspect_pct"][a]
        out.append(f"| {a} | {sum(v.values())} | {v['filled']} | {v['tbd']} | {v['open']} | "
                   + (f"{p:.0%}" if p is not None else "never asked (no such elements)") + " |")
    out += ["", "| Question | aspect | filled | tbd | open |", "|---|---|---|---|---|"]
    for qid, (classes, aspect, text, _) in CATALOGUE.items():
        v = cov["questions"].get(qid)
        if v:
            out.append(f"| {text} ({'/'.join(classes)}) | {aspect} | {v['filled']} | {v['tbd']} | {v['open']} |")
    opened = [r for r in cov["rows"] if r["state"] == "open" and not r.get("decided")]
    n_dec = sum(1 for r in cov["rows"] if r["state"] == "open" and r.get("decided"))
    if n_dec:
        out += ["", f"{n_dec} open questions already decided TBD (gap_decisions.jsonl), not listed: model one only "
                "with a passage the decision did not have"]
    if opened and n_open:
        out += ["", f"Open, first {min(n_open, len(opened))} of {len(opened)}:"]
        out += [f"- {r['element']} ({r['class']}): {CATALOGUE[r['question']][2]}" for r in opened[:n_open]]
    return "\n".join(out)


def read_decisions(path: Path) -> list[dict]:
    if not path.is_file():
        return []
    return [json.loads(x) for x in path.read_text(encoding="utf-8").splitlines() if x.strip()]


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("--profile", default="balanced", choices=sorted(PROFILES))
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--open", type=int, default=20, help="list this many open questions")
    ap.add_argument("--decisions", type=Path,
                    help="gap_decisions.jsonl (default: the project's, when the model is PROJ/rounds/rNN/model.sysml)")
    a = ap.parse_args()
    cov = coverage(mi.load(a.model), a.profile, read_decisions(a.decisions or a.model.resolve().parents[2]
                                                               / "gap_decisions.jsonl"))
    print(json.dumps({k: v for k, v in cov.items() if k != "rows"} | {"rows": cov["rows"]}, indent=1)
          if a.json else markdown(cov, a.open))


if __name__ == "__main__":
    main()
