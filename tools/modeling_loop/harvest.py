#!/usr/bin/env python3
"""Harvest: the values and names a passage states that the model does not have yet, and the log of what was
decided about each, so one read or one filled gap yields every fact it holds, and nothing is asked twice.

  harvest.py list <model.sysml> <wiki> [--since OLD.sysml] [--seen transcript.jsonl ...] [--log outcomes.jsonl]
                  [--passage "Page.md:LINE" ...] [--related] [--top N] [--json]
  harvest.py decide --log outcomes.jsonl --id ID --decision D [--element E] [--note TEXT]

`list` takes passages and reports their unmodeled items:
  - the passages given with --passage; else the passages cited for the first time since --since (the passages a
    fill or a fix round just used); else every cited passage, and with --seen every seen passage naming a model
    element;
  - the other passages of their sections (a paragraph's neighbours, a table's other rows), at lower priority;
  - with --related, the `Related:` targets of their sections, lowest priority, where they name a model element.
An item is a quantity (`7.2 V`, `30%`) or a name (`MCX-N`, `Lunar Roving Vehicle`) of the passage that is not in
the model (quotes included) and not decided in the log. Each has a stable id (page, line, item).

`decide` appends one decision to the log: modeled, other_element (it belongs to another element: say which),
out_of_scope, not_a_value (a date, a count of something unmodeled), duplicate, not_found (not stated after all).
A decided item is never listed again; `gap_report.py --log` drops it too.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import wiki_kb  # noqa: E402

DECISIONS = ("modeled", "other_element", "out_of_scope", "not_a_value", "duplicate", "not_found")
WHY_WEIGHT = {"given": 3.0, "newly cited": 3.0, "cited": 2.0, "seen": 1.5, "same section": 1.0, "related": 0.5}


def item_id(path: str, line: int, item: str) -> str:
    return hashlib.sha1(f"{path}|{line}|{gr.norm(item)}".encode()).hexdigest()[:10]


def read_log(path: Path | None) -> dict[str, dict]:
    """Decisions by item id; for names also by `name:<normalised name>`, since a name declined once (a place, a
    person) is declined wherever it appears."""
    out = {}
    if path and path.exists():
        for ln in path.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                d = json.loads(ln)
                out[d["id"]] = d
                if d.get("type") == "name" and d["decision"] != "modeled":
                    out["name:" + gr.norm(d["item"])] = d
    return out


def sentence(text: str, item: str) -> str:
    text = gr.prose(text)
    i = text.find(item)
    if i < 0:
        return text[:200]
    dot = text.rfind(". ", 0, i)
    a = max(dot + 2 if dot >= 0 else 0, i - 160)
    b = text.find(". ", i)
    return text[a:(b + 1 if 0 <= b < i + 200 else i + 200)].strip()


def passage_items(c: gr.Corpus, text: str, names: bool = False) -> list[tuple[str, str]]:
    """(type, item) for each quantity (and, with names, each specific name) of the text the model lacks."""
    out, prose = [], gr.prose(text)
    for q in sorted({x.strip() for x in gr.QUANTITY.findall(prose)}):
        if re.sub(r"[\s,]", "", q.lower()) not in c.model_compact:
            out.append(("quantity", q))
    if names and len(prose.split()) >= 8:  # names in sentences, not in menus
        for n in sorted(set(gr.NAME.findall(prose))):
            t = gr.norm(n)
            if len(t) >= 3 and t not in gr.STOP and t not in c.generic and not re.search(rf"\b{re.escape(t)}\b",
                                                                                        c.model_norm):
                out.append(("name", n))
    return out


def pick_passages(c: gr.Corpus, given: list[str], since: dict | None, related: bool) -> list[tuple]:
    """(section, passage, why) to harvest, best reason first, each passage once."""
    where = {(s["path"], p["line"]): (s, p) for s in c.sections for p in s["passages"]}
    chosen = []
    if given:
        for g in given:
            path, _, line = g.rpartition(":")
            hit = where.get((path, int(line))) if line.isdigit() else None
            if hit is None:  # a line inside a passage: the passage that holds it
                hit = next(((s, p) for (pp, ln), (s, p) in sorted(where.items()) if pp == path and ln <= int(line or 0)
                            ), None) if line.isdigit() else None
            if hit:
                chosen.append((*hit, "given"))
    elif since is not None:  # passages a quote added since points to, even if an older quote cites them too
        old = {gr.norm(q) for _, _, q in since["quotes"]}
        new = [q for q in c.quotes if q not in old]
        for s, p in where.values():
            if any(q in p["norm"] for q in new):
                chosen.append((s, p, "newly cited"))
    else:
        for s, p in where.values():
            if p["cited"]:
                chosen.append((s, p, "cited"))
            elif p["seen"] and c.term_hits(p["norm"]):
                chosen.append((s, p, "seen"))
    picked = {(s["path"], p["line"]) for s, p, _ in chosen}
    more = []
    for s, p, _ in list(chosen):
        for q in s["passages"]:  # neighbours only where they name something the model has
            if (s["path"], q["line"]) not in picked and c.term_hits(q["norm"]):
                picked.add((s["path"], q["line"]))
                more.append((s, q, "same section"))
        if related:
            for target, _ in s["related"]:
                t = c.resolve(target)
                for q in (t["passages"] if t else []):
                    if (t["path"], q["line"]) not in picked and c.term_hits(q["norm"]):
                        picked.add((t["path"], q["line"]))
                        more.append((t, q, "related"))
    return chosen + more


def harvest(model_path: Path, wiki_dir: Path, *, since: Path | None = None, seen: list[Path] = (),
            log: Path | None = None, passages: list[str] = (), related: bool = False,
            names: bool = False) -> list[dict]:
    model = gr.parse_model(model_path.read_text(encoding="utf-8"))
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), model, gr.seen_shingles(list(seen)))
    c.generic = {t for t, df in c.name_df().items() if df > max(gr.Corpus.GENERIC * len(c.sections), 15)}
    old = gr.parse_model(since.read_text(encoding="utf-8")) if since else None
    decided = read_log(log)
    out, shown = [], {}
    for sec, ps, why in pick_passages(c, list(passages), old, related):
        for typ, item in passage_items(c, ps["text"], names):
            iid = item_id(sec["path"], ps["line"], item)
            if iid in decided or (typ == "name" and "name:" + gr.norm(item) in decided):
                continue
            key = re.sub(r"\s", "", item.lower())  # one item once: `3U` in four passages is one decision
            if key in shown:
                shown[key]["also"] += 1
                continue
            out.append({"id": iid, "type": typ, "item": item, "path": sec["path"], "line": ps["line"],
                        "heading": sec["heading"], "why": why, "context": sentence(ps["text"], item),
                        "names": c.term_hits(ps["norm"])[:3],
                        "also": 0,
                        "priority": round(WHY_WEIGHT[why] * (1.5 if typ == "quantity" else 1.0)
                                          * (1.3 if c.term_hits(ps["norm"]) else 1.0), 2)})
            shown[key] = out[-1]
    return sorted(out, key=lambda x: (-x["priority"], x["path"], x["line"]))


def decide(log: Path, iid: str, decision: str, element: str = "", note: str = "", known: dict | None = None):
    if decision not in DECISIONS:
        raise SystemExit(f"decision must be one of {', '.join(DECISIONS)}")
    rec = {"id": iid, "decision": decision, "element": element, "note": note}
    if known:
        rec.update({k: known[k] for k in ("type", "item", "path", "line") if k in known})
    with log.open("a", encoding="utf-8") as f:
        f.write(json.dumps(rec) + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    ls = sub.add_parser("list")
    ls.add_argument("model", type=Path)
    ls.add_argument("wiki", type=Path)
    ls.add_argument("--since", type=Path)
    ls.add_argument("--seen", type=Path, nargs="*", default=[])
    ls.add_argument("--log", type=Path)
    ls.add_argument("--passage", action="append", default=[])
    ls.add_argument("--related", action="store_true")
    ls.add_argument("--names", action="store_true", help="also names (MCX-N, Lunar Roving Vehicle), not only values")
    ls.add_argument("--top", type=int, default=10)
    ls.add_argument("--json", action="store_true")
    dc = sub.add_parser("decide")
    dc.add_argument("--log", type=Path, required=True)
    dc.add_argument("--id", required=True)
    dc.add_argument("--decision", required=True, choices=DECISIONS)
    dc.add_argument("--element", default="")
    dc.add_argument("--note", default="")
    dc.add_argument("--item", default="", help="the item text, recorded for reading the log")
    a = ap.parse_args()
    if a.cmd == "decide":
        decide(a.log, a.id, a.decision, a.element, a.note, {"item": a.item} if a.item else None)
        print(f"logged {a.id}: {a.decision}")
        return
    items = harvest(a.model, a.wiki, since=a.since, seen=a.seen, log=a.log, passages=a.passage, related=a.related,
                    names=a.names)
    if a.json:
        print(json.dumps(items[:a.top] if a.top else items, indent=1))
        return
    print(f"{len(items)} unmodeled items" + (f", first {a.top}" if len(items) > a.top else "") + ":")
    for it in items[:a.top]:
        print(f"[{it['id']}] {it['item']}  ({it['type']}, {it['why']}) {it['path']} (line {it['line']}) "
              f"§ {it['heading']}" + (f" (and {it['also']} more passages)" if it["also"] else "")
              + f"\n    \"{it['context'][:220]}\"")


if __name__ == "__main__":
    main()
