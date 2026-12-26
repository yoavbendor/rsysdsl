"""An index of an emitted SysML model: every definition with what the language lets it say about itself.

For each `<kind> def` (part, item, port, interface, action, state, requirement, calc, constraint, enum, ...):
its supers, product-line role, doc, attributes (value, TBD reason, sources), and the usages inside it: parts,
ports, items in/out, perform / exhibit / satisfy / verify, connect / interface / flow ends, states,
transitions (source, trigger, guard, target), successions (first/then), entry actions and subactions.

It reads the emitted `.sysml` text (one statement per line, as `rsysdsl emit` writes it); comments and strings
are masked first, so a `{` or `;` inside a doc or a TBD reason does not move the structure. Domain-free: it knows
the language, nothing about what a model is about.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402

KINDS = ("part", "item", "port", "interface", "connection", "action", "state", "requirement", "calc",
         "constraint", "enum", "attribute", "occurrence", "verification", "use case", "analysis", "flow")
DEF = re.compile(r"^(abstract\s+)?(" + "|".join(k.replace(" ", r"\s+") for k in KINDS) + r")\s+def\s+"
                 r"(?:<'[^']*'>\s*)?(\w+)(?:\s*:>\s*([\w:, ]+))?")
USAGE = re.compile(r"^(?:ref\s+|abstract\s+|in\s+|out\s+|inout\s+)*(part|item|port|action|state|attribute|"
                   r"requirement|occurrence|calc|constraint)\s+(?::>>\s*)?(\w+)?\s*(?:\[([^\]]*)\])?\s*"
                   r"(?::\s*(~?[\w:]+))?\s*(?:\[([^\]]*)\])?")
DIRECTION = re.compile(r"^(?:ref\s+)?(in|out|inout)\s+(?:item|attribute|part)?\s*(\w+)?\s*:\s*(~?[\w:]+)")
VERB = re.compile(r"^(perform|exhibit|satisfy|verify|include)\s+(?:action|state|requirement|use\s+case)?\s*"
                  r"(\w+)?\s*(?::\s*([\w:]+))?")
CONNECT = re.compile(r"^(?:connect|interface|flow|connection|message|bind)\b.*?\b(?:connect\s+)?"
                     r"([\w.]+)\s+to\s+([\w.]+)")
TRANSITION = re.compile(r"^transition\s+(?:\w+\s+)?first\s+(\w+)"
                        r"(?:\s+accept\s+((?:after|when)\s+.+?|(?:\w+\s*:\s*)?[\w:]+))?"
                        r"(?:\s+if\s+(.+?))?(?:\s+do\s+.+?)?\s+then\s+(\w+)")
# `transition ... do action a : A { in x = y; } then b`: the arguments of the effect stand between it and its target
EFFECT_ARGUMENTS = re.compile(r"^(\s*transition\b[^\n{]*)\{[^{}]*\}\s*then\b", re.M)
SUCCESSION = re.compile(r"^(?:succession\s+)?first\s+([\w.]+)\s+then\s+([\w.]+)")
THEN = re.compile(r"^then\s+(\w+)\s*;")


def _blank(el: dict) -> None:
    for k in ("parts", "ports", "items", "performs", "exhibits", "satisfies", "verifies", "connects", "states",
              "transitions", "successions", "actions", "refs", "params"):
        el.setdefault(k, [])


def index(text: str) -> dict:
    """{"elements": {name: {...}}, "quotes", "text"}: gap_report.parse_model's attributes and sources, plus the
    usages above for every definition."""
    base = gr.parse_model(text)
    masked, _docs, _strs = gr._mask(text)
    elements = base["elements"]
    stack: list[dict] = []
    pkg = ""
    for raw in EFFECT_ARGUMENTS.sub(r"\1then", masked).splitlines():
        line = re.sub(r"/\*#\d+\*/", "", raw).strip()
        owner = next((s["el"] for s in reversed(stack) if s.get("el") is not None), None)
        m = DEF.match(line)
        frame: dict = {"el": None}
        if line.startswith("package ") and line.endswith("{"):
            pkg = line.split()[1].strip("{'")
        elif m:
            name = m.group(3)
            el = elements.setdefault(name, {"kind": m.group(2), "role": "", "attrs": {}, "doc": "",
                                            "supers": [s.strip() for s in (m.group(4) or "").split(",") if s.strip()]})
            el["kind"] = re.sub(r"\s+", " ", m.group(2))
            el["abstract"] = bool(m.group(1))
            el["package"] = pkg
            el["owner"] = owner["name"] if owner else ""
            el["name"] = name
            _blank(el)
            frame["el"] = el
        elif owner is not None:
            d = re.match(r"^\s*doc\s*/\*#(\d+)\*/", raw)
            sub = stack[-1].get("sub") if stack else None
            if d and sub and (u := USAGE.match(sub)) and u.group(2):  # a usage's own doc: `port rf : P { doc /* */ }`
                owner.setdefault("usage_docs", {})[u.group(2)] = _docs[int(d.group(1))]
            else:
                _usage(owner, line, stack)
        opens, closes = line.count("{"), line.count("}")
        if opens > closes:
            if frame["el"] is None and owner is not None:
                frame["sub"] = line  # a usage with a body: a state, an action, a transition
            stack.append(frame)
        for _ in range(closes - opens):
            if stack:
                stack.pop()
    for el in elements.values():
        _blank(el)
        el.setdefault("name", "")
        el.setdefault("abstract", False)
    return {"elements": elements, "quotes": base["quotes"], "text": base["text"]}


def _usage(el: dict, line: str, stack: list[dict]) -> None:
    """Record one statement inside a definition."""
    if t := TRANSITION.match(line):
        trigger = re.sub(r"^\w+\s*:\s*", "", t.group(2) or "")  # `payload : Pressed` is triggered by Pressed
        el["transitions"].append({"from": t.group(1), "trigger": trigger, "guard": (t.group(3) or "").strip(),
                                  "to": t.group(4)})
        return
    if s := SUCCESSION.match(line):
        el["successions"].append((s.group(1), s.group(2)))
        return
    if t := THEN.match(line):
        el["successions"].append(("entry", t.group(1)))
        return
    if c := CONNECT.match(line):
        el["connects"].append((c.group(1), c.group(2), line.split()[0]))
        return
    if v := VERB.match(line):
        key = {"perform": "performs", "exhibit": "exhibits", "satisfy": "satisfies", "verify": "verifies",
               "include": "performs"}[v.group(1)]
        el[key].append(v.group(3) or v.group(2) or "")
        return
    if d := DIRECTION.match(line):
        el["params"].append((d.group(1), d.group(2) or "", d.group(3)))
        if el["kind"] == "port":
            el["items"].append((d.group(1), d.group(3)))
        return
    if u := USAGE.match(line):
        kind, name, typ = u.group(1), u.group(2) or "", (u.group(4) or "").lstrip("~")
        mult = u.group(3) or u.group(5) or ""
        if line.startswith("ref "):
            el["refs"].append((kind, name, typ))
        elif kind == "part":
            el["parts"].append((name, typ, mult))
        elif kind == "port":
            el["ports"].append((name, (u.group(4) or ""), mult))
        elif kind == "state":
            el["states"].append(name)
        elif kind == "action":
            el["actions"].append((name, typ))
        elif kind == "item":
            el["items"].append(("", typ))


def load(path: Path) -> dict:
    return index(Path(path).read_text(encoding="utf-8"))
