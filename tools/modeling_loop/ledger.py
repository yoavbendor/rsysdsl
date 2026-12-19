"""The fact ledger: what a model asserts, as typed facts with their sources, kept across rounds.

A model is a structure and a store of facts at once; a structural fix (a variant turned into two features) moves
facts around. The ledger keeps the facts apart from the structure so the loop can be strict about them: a round
may add facts and correct them, but a fact the model stops stating without a recorded reason is *lost*, and the
ratchet rejects the round.

Fact relations come from the language, not from any domain:

  has_value    Element.attr = value            (source: the attribute's `Source:` quote)
  tbd          Element[.attr] is open           (the TBD reason)
  part_of      Part -> Owner (usage name, multiplicity)
  variant_of   Variant -> Base                 (`:>` between two defs of one kind)
  selects      Product -> Feature              (a product's or feature's other supers)
  has_port     Element -> PortDef
  connects     a -> b in Owner
  performs     Element -> Action
  exhibits     Element -> StateDef
  has_state    StateDef -> state
  transition   StateDef: from -> to on trigger [guard]
  precedes     Owner: a -> b                    (successions, `then`)
  satisfies    Element -> Requirement
  verifies     Element -> Requirement
  flows        PortDef -> Item (direction)

    ledger.py facts MODEL.sysml [--json]                   the facts a model states
    ledger.py update LEDGER.jsonl MODEL.sysml --round N    add new facts; report lost and changed ones
    ledger.py retract LEDGER.jsonl --id ID --reason TEXT   a fact the sources do not support (or that moved)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import signal
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import model_index as mi  # noqa: E402

SRC = re.compile(r"Source:\s*(.+?)\s*\(lines? (\d+)(?:\s*[-\u2013]\s*(\d+))?\):\s*\"([^\"]+)\"")


def _base(t: str) -> str:
    return (t or "").lstrip("~").split("::")[-1]


def _key(relation: str, subject: str, obj: str) -> str:
    return f"{relation}|{subject}|{obj}"


def fid(key: str) -> str:
    return hashlib.sha1(key.encode()).hexdigest()[:10]


def _sources(doc: str) -> list[dict]:
    """`Source: page.md (line N): "quote"`; a range `(lines N-M)` keeps its last line in `to`."""
    return [{"path": p, "line": int(n), "quote": q, **({"to": int(m)} if m and int(m) > int(n) else {})}
            for p, n, m, q in SRC.findall(doc or "")]


def facts(ix: dict) -> list[dict]:
    """Every fact the indexed model states. Value facts are keyed by Element.attr (the value is what may change);
    the others by (relation, subject, object)."""
    out = []

    def add(relation, subject, obj="", value=None, sources=(), extra=None):
        key = _key(relation, subject, obj)
        f = {"id": fid(key), "key": key, "relation": relation, "subject": subject, "object": obj,
             "sources": list(sources)}
        if value is not None:
            f["value"] = value
        if extra:
            f.update(extra)
        out.append(f)

    els = ix["elements"]
    for name, el in els.items():
        kind = el["kind"]
        same_kind_supers = [s for s in map(_base, el["supers"]) if s in els and els[s]["kind"] == kind]
        if el.get("role") in ("product", "feature") or any(els[s].get("role") == "feature" for s in same_kind_supers):
            for s in same_kind_supers:
                add("selects" if els[s].get("role") in ("feature", "core") else "variant_of", name, s)
        else:
            for s in same_kind_supers:
                add("variant_of", name, s)
        for a, at in el["attrs"].items():
            subj = f"{name}.{a}"
            src = _sources(at.get("doc", ""))
            if at.get("value"):
                add("has_value", subj, "", value=at["value"], sources=src)
            elif at.get("tbd"):
                add("tbd", subj, "", value=at["tbd"])
        if el.get("tbd") and not any(at.get("tbd") == el["tbd"] for at in el["attrs"].values()):
            add("tbd", name, "", value=el["tbd"])
        el_src = _sources(el.get("doc", ""))
        own = el.get("usage_docs", {})
        for usage, typ, mult in el["parts"]:
            if typ:
                add("part_of", _base(typ), name, sources=_sources(own.get(usage, "")) or el_src,
                    extra={"usage": usage, "mult": mult})
        for usage, typ, _ in el["ports"]:
            if typ:
                add("has_port", name, _base(typ), sources=_sources(own.get(usage, "")))
        for a, b, how in el["connects"]:
            add("connects", name, f"{a}->{b}", extra={"how": how})
        for a in el["performs"]:
            add("performs", name, _base(a))
        for usage, typ in el["actions"]:
            add("performs", name, _base(typ) or usage)
        for s in el["exhibits"]:
            add("exhibits", name, _base(s))
        for s in el["states"]:
            add("has_state", name, s)
        for t in el["transitions"]:
            add("transition", name, f"{t['from']}->{t['to']}", extra={"trigger": t["trigger"], "guard": t["guard"]})
        for a, b in el["successions"]:
            add("precedes", name, f"{a}->{b}")
        for r in el["satisfies"]:
            add("satisfies", name, _base(r))
        for r in el["verifies"]:
            add("verifies", name, _base(r))
        if kind == "port":
            for d, t in el["items"]:
                add("flows", name, _base(t), extra={"direction": d})
    seen, uniq = set(), []
    for f in out:
        if f["key"] not in seen:
            seen.add(f["key"])
            uniq.append(f)
    return uniq


def read(path: Path) -> dict[str, dict]:
    """The ledger: key -> its latest record."""
    led = {}
    if path.exists():
        for line in path.read_text(encoding="utf-8").splitlines():
            if line.strip():
                r = json.loads(line)
                led[r["key"]] = r
    return led


def _num(v: str) -> str:
    """A value written two ways (`37.0 * WH`, `37 [Wh]`) compares as its number and unit words."""
    return gr.norm(re.sub(r"(\d+)\.0\b", r"\1", str(v)).replace("*", " "))


def diff(led: dict[str, dict], now: list[dict]) -> dict:
    """new (revived: also new, a retracted or moved fact the model states again) / changed (a value fact with another value) / lost (an active fact the model no longer states) /
    filled (a TBD whose attribute, or whose element's attribute, now has a value) / renamed (a lost fact whose relation, object, value and sources reappear under another subject)."""
    active = {k: r for k, r in led.items() if r.get("status", "active") == "active"}
    cur = {f["key"]: f for f in now}
    # a fact the model states again after a retraction (or a move): new again, so it is recorded and judged again
    revived = [(led[k], f) for k, f in cur.items() if k in led and led[k].get("status") in ("retracted", "moved")]
    new = [f for k, f in cur.items() if k not in led] + [f for _, f in revived]
    changed = [(active[k], f) for k, f in cur.items() if k in active and "value" in f
               and _num(active[k].get("value", "")) != _num(f["value"])]
    lost = [r for k, r in active.items() if k not in cur]
    # a TBD whose attribute now has a value is filled, not lost (the value itself is checked like any new value)
    values = {f["subject"]: f for f in now if f["relation"] == "has_value"}
    # an element's own TBD (a requirement with no condition yet) is filled when one of its attributes now has a value
    owner = {}
    for f in now:
        if f["relation"] == "has_value" and "." in f["subject"]:
            owner.setdefault(f["subject"].split(".", 1)[0], f)
    filled = [(r, values.get(r["subject"]) or owner[r["subject"]]) for r in lost if r["relation"] == "tbd"
              and (r["subject"] in values or ("." not in r["subject"] and r["subject"] in owner))]
    lost = [r for r in lost if not any(r is o for o, _ in filled)]
    renamed = []
    for r in list(lost):
        sig = (r["relation"], r["object"], _num(r.get("value", "")), json.dumps(r.get("sources", []), sort_keys=True))
        twin = next((f for f in new if (f["relation"], f["object"], _num(f.get("value", "")),
                                        json.dumps(f.get("sources", []), sort_keys=True)) == sig
                     and (r.get("sources") or r.get("value"))), None)
        if twin:
            renamed.append((r, twin))
            lost.remove(r)
    return {"new": new, "revived": revived, "changed": changed, "lost": lost, "renamed": renamed, "filled": filled}


def update(path: Path, model: Path, rnd: int, write: bool = True) -> dict:
    """Merge a model's facts into the ledger. New facts are added (round `rnd`); a changed value is recorded as a
    new version of the fact; a renamed fact moves with its old id kept in `was`. Lost facts are only reported:
    the ratchet decides."""
    led = read(path)
    now = facts(mi.load(model))
    d = diff(led, now)
    recs = []
    back = {f["key"]: old for old, f in d["revived"]}
    for f in d["new"]:
        if any(f is t for _, t in d["renamed"]):
            continue
        rec = dict(f, status="active", round=rnd)
        if f["key"] in back:
            rec.update(revived_from=back[f["key"]].get("round"), retract_reason=back[f["key"]].get("reason", ""))
        recs.append(rec)
    for old, f in d["changed"]:
        recs.append(dict(f, status="active", round=rnd, was_value=old.get("value"), history=old.get("history", 0) + 1))
    for old, f in d["filled"]:
        recs.append(dict(old, status="filled", filled_by=f["key"], round=rnd))
    for old, f in d["renamed"]:
        recs.append(dict(old, status="moved", moved_to=f["key"], round=rnd))
        recs.append(dict(f, status="active", round=rnd, was=old["key"]))
    if write and recs:
        with path.open("a", encoding="utf-8") as fh:
            for r in recs:
                fh.write(json.dumps(r) + "\n")
    return d


def retract(path: Path, key_or_id: str, reason: str, rnd: int = 0) -> dict:
    led = read(path)
    r = led.get(key_or_id) or next((x for x in led.values() if x["id"] == key_or_id), None)
    if r is None:
        raise SystemExit(f"no fact {key_or_id} in {path}")
    rec = dict(r, status="retracted", reason=reason, round=rnd)
    with path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(rec) + "\n")
    return rec


def cited(f: dict, els: dict) -> list[dict]:
    """The Source lines a fact rests on: its own; for a transition, the trigger's and then the source state's; for a
    state, the state's own doc; else those of the elements it names (what a judge reads, what a dispute cites)."""
    if f.get("sources"):
        return f["sources"]
    subj = f["subject"].split(".")[0]
    own = els.get(subj, {}).get("usage_docs", {})
    if f["relation"] == "transition":
        src = _sources(els.get(f.get("trigger", ""), {}).get("doc", "")) or _sources(own.get(f["object"].split("->")[0], ""))
        if src:
            return src
    if f["relation"] == "has_state" and (src := _sources(own.get(f["object"], ""))):
        return src
    if f["relation"] in ("satisfies", "verifies"):  # what the requirement says, then where the part is
        req = _sources(els.get(f["object"].split(".")[0], {}).get("doc", ""))
        part = _sources(els.get(subj, {}).get("doc", ""))
        if req or part:
            return req[:1] + part[:1] if req and part else req or part
    for name in (subj, f["object"].split("->")[0].split(".")[0]):
        if src := _sources(els.get(name, {}).get("doc", "")):
            return src
    return []


def summary(led: dict[str, dict]) -> dict:
    by = {}
    for r in led.values():
        st = r.get("status", "active")
        by.setdefault(st, {}).setdefault(r["relation"], 0)
        by[st][r["relation"]] += 1
    return by


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("facts")
    f.add_argument("model", type=Path)
    f.add_argument("--json", action="store_true")
    u = sub.add_parser("update")
    u.add_argument("ledger", type=Path)
    u.add_argument("model", type=Path)
    u.add_argument("--round", type=int, required=True)
    u.add_argument("--dry", action="store_true")
    r = sub.add_parser("retract")
    r.add_argument("ledger", type=Path)
    r.add_argument("--id", required=True)
    r.add_argument("--reason", required=True)
    r.add_argument("--round", type=int, default=0)
    a = ap.parse_args()
    if a.cmd == "facts":
        fs = facts(mi.load(a.model))
        if a.json:
            print(json.dumps(fs, indent=1))
        else:
            for x in fs:
                print(f"{x['relation']:<11} {x['subject']} {x['object']} {x.get('value', '')}"[:160])
    elif a.cmd == "update":
        d = update(a.ledger, a.model, a.round, write=not a.dry)
        print(f"new {len(d['new']) - len(d['renamed'])}, changed {len(d['changed'])}, renamed {len(d['renamed'])}, "
              f"lost {len(d['lost'])}")
        for x in d["lost"]:
            print(f"  lost [{x['id']}] {x['relation']} {x['subject']} {x['object']} {x.get('value', '')}"[:160])
        for old, x in d["changed"]:
            print(f"  changed [{x['id']}] {x['subject']}: {old.get('value')} -> {x.get('value')}"[:160])
    else:
        rec = retract(a.ledger, a.id, a.reason, a.round)
        print(f"retracted {rec['id']}: {rec['relation']} {rec['subject']}")


if __name__ == "__main__":
    main()
