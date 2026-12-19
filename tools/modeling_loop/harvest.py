#!/usr/bin/env python3
"""Harvest: the values and names a passage states that the model does not have yet, and the log of what was
decided about each, so one read or one filled gap yields every fact it holds, and nothing is asked twice.

  harvest.py list <model.sysml> <wiki> [--since OLD.sysml] [--seen transcript.jsonl ...] [--log outcomes.jsonl]
                  [--passage "Page.md:LINE" ...] [--related] [--top N] [--json]
  harvest.py decide --log outcomes.jsonl --model M.sysml --id ID --item ITEM --decision D [reason, see below]

`list` takes passages and reports their unmodeled items:
  - the passages given with --passage; else the passages cited for the first time since --since (the passages a
    fill or a fix round just used); else every cited passage, and with --seen every seen passage naming a model
    element;
  - the other passages of their sections (a paragraph's neighbours, a table's other rows), at lower priority;
  - with --related, the `Related:` targets of their sections, lowest priority, where they name a model element.
An item is a quantity (`7.2 V`, `30%`) or a name (`MCX-N`, `Lunar Roving Vehicle`) of the passage that is not in
the model (quotes included) and not decided in the log. Each has a stable id (page, line, item).

`decide` appends one decision to the log, after checking its reason against the model and the wiki:
  modeled       --element E.attr (or --req ID_OR_NAME with --kind req) that exists and holds it
  duplicate     --element E.attr (or --req ID_OR_NAME with --kind req) that exists and has a value
  contradicted  --source page.md:LINE that states another value in the same unit
  not_a_value   --what date|time|id|count|range|rank
  out_of_scope  --about "<what it is about>", refused when that names an element of the model (its name or a
                phrase its doc gives it; a single generic word such as "card" alone is not a name); for
                requirements (--kind req), refused when --about names an element of the model
  tbd           --element E.attr that exists and is a TBD with its reason (the wiki does not state the value)
  superseded    --source page.md:LINE pointing to an existing passage in the wiki (for --kind req)
  not_a_requirement  --about "<why>" (for --kind req; refused when the passage says `shall`)
A decided item is never listed again; `gap_report.py --log` and `req_finder.py --log` drop it too.

Table rows are not split into cells: each table gives one item per column worth a decision (tables.py), and
per-row columns (dates, crews, serial numbers) are left out unless a model attribute names them.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import signal
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import tables  # noqa: E402
import wiki_kb  # noqa: E402

DECISIONS = ("modeled", "duplicate", "contradicted", "not_a_value", "out_of_scope", "tbd",
             "superseded", "not_a_requirement")
GENERIC = {"card", "module", "part", "unit", "system", "board", "processor", "subsystem", "assembly", "component",
           "device", "sensor", "controller", "structure", "mission", "product", "core", "bus", "payload", "set"}
NOT_A_VALUE = ("date", "time", "id", "count", "range", "rank")
WHY_WEIGHT = {"given": 3.0, "newly cited": 3.0, "cited": 2.0, "seen": 1.5, "same section": 1.0, "related": 0.5}
# `shall` is the one word that makes a passage a requirement in almost every spec; `must`, `is responsible for`
# and `required to` also turn up in prose that obliges no one, so they do not block `not_a_requirement`.
SHALL = re.compile(r"\bshall\b", re.I)
SHALL_MSG = (
    "the passage states `shall`: it is a requirement. Model it (a #[sysml::requirement], with a "
    "#[sysml::part] stub or #[sysml::tbd] for what the model does not have yet, or #[sysml::require_logic(...)] "
    "for wording without numbers), or record it `superseded --source <page>.md:<line>` or "
    "`out_of_scope --about \"<what it is about>\"`"
)


def passage_at(wiki_dir: Path | None, path: str, line: int) -> str:
    """The passage that starts at `path` line `line` of the wiki (up to the next blank line), or ''."""
    f = (wiki_dir / path) if wiki_dir and path else None
    if not (f and f.is_file() and line > 0):
        return ""
    out = []
    for ln in f.read_text(encoding="utf-8").splitlines()[line - 1:line + 40]:
        if not ln.strip():
            break
        out.append(ln)
    return " ".join(out)


def item_passage(wiki_dir: Path | None, item: str, path: str = "", line: int = 0) -> str:
    """The passage a requirement item points at: --path/--line, or an item written as `<page>.md:<line>`."""
    if not (path and line):
        m = re.match(r"^([^:\s]+\.md):(\d+)$", item)
        if m:
            path, line = m.group(1), int(m.group(2))
    return passage_at(wiki_dir, path, line)
REQ_DEF_RE = re.compile(
    r"^\s*(?:abstract\s+)?requirement\s+def\s+(?:<['\"]?([^'\">]+)['\"]?>\s*)?(\w+)",
    re.M,
)


def item_id(path: str, line: int, item: str) -> str:
    return hashlib.sha1(f"{path}|{line}|{gr.norm(item)}".encode()).hexdigest()[:10]


def req_at(path: str, line: int) -> str:
    """The key of a requirement decision by its passage: req_finder lists a candidate by its passage key, while
    the modeler logs it with whatever --item text it gives, so the page and line are what both agree on."""
    return f"reqat:{path}:{line}"


def read_log(path: Path | None) -> dict[str, dict]:
    """Decisions by item id; for names also by `name:<normalised name>`, and for requirements also by
    `req:<normalised item>` and, when logged with --path and --line, by `reqat:<page>:<line>`."""
    out = {}
    if path and path.exists():
        for ln in path.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                d = json.loads(ln)
                if d["decision"] == "reopened":  # recheck: the reason no longer holds, the item is open again
                    old = out.pop(d["id"], None)
                    if old and old.get("type") == "name":
                        out.pop("name:" + gr.norm(old["item"]), None)
                    if old and old.get("type") == "req":
                        out.pop("req:" + gr.norm(old["item"]), None)
                        if old.get("path") and old.get("line"):
                            out.pop(req_at(old["path"], old["line"]), None)
                    continue
                out[d["id"]] = d
                if d.get("type") == "name" and d["decision"] != "modeled":
                    out["name:" + gr.norm(d["item"])] = d
                if d.get("type") == "req":
                    out["req:" + gr.norm(d["item"])] = d
                    if d.get("path") and d.get("line"):
                        out[req_at(d["path"], d["line"])] = d
    return out


def recheck(log: Path, model_path: Path, wiki_dir: Path | None) -> list[dict]:
    """Check every standing decision against the current model and wiki; reopen (append `reopened`) those whose
    reason no longer holds, e.g. `modeled` by an attribute since removed. Returns the reopened records."""
    model = gr.parse_model(model_path.read_text(encoding="utf-8"))
    out = []
    for iid, d in read_log(log).items():
        if iid.startswith(("name:", "req:", "reqat:")) or not d.get("item"):
            continue
        why = check(d["decision"], d["item"], model, wiki_dir, d.get("element", ""), d.get("source", ""),
                    d.get("what", ""), d.get("about", ""), kind=d.get("type", ""), req=d.get("req", ""),
                    passage=item_passage(wiki_dir, d["item"], d.get("path", ""), d.get("line", 0)))
        if why:
            out.append({"id": iid, "decision": "reopened", "item": d["item"], "note": why,
                        **{k: d[k] for k in ("path", "line", "type") if k in d}})
    if out:
        with log.open("a", encoding="utf-8") as f:
            f.writelines(json.dumps(r) + "\n" for r in out)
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
    out, shown, done_tables, seen_cols = [], {}, set(), set()
    for sec, ps, why in pick_passages(c, list(passages), old, related):
        table = tables.table_of(c, sec["path"], ps["line"])
        if table is not None:  # a row: its cells are decided by column, once per table
            if id(table) not in done_tables:
                done_tables.add(id(table))
                out += column_entries(c, table, why, decided, seen_cols)
            continue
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


def column_entries(c: gr.Corpus, table: dict, why: str, decided: dict, seen_cols: set) -> list[dict]:
    out = []
    for col in tables.column_items(c, table):
        if (col["path"], col["item"]) in seen_cols:   # the same table in two formats on one page
            continue
        seen_cols.add((col["path"], col["item"]))
        iid = item_id(col["path"], table["rows"][0]["line"], "column:" + col["item"])
        if iid in decided:
            continue
        weight = {"distinguishing": 2.0, "constant": 1.2, "per_row": 0.8}[col["class"]]
        out.append(dict(col, id=iid, why=why, names=[], also=0, priority=round(WHY_WEIGHT[why] * weight, 2)))
    return out


def _req_defs(model: dict) -> list[tuple[str, str]]:
    """Return [(short_name, def_name), ...] for every `requirement def` in the model."""
    text = model.get("text") or ""
    if text:
        masked, _, _ = gr._mask(text)
        return [((m.group(1) or "").strip(), m.group(2)) for m in REQ_DEF_RE.finditer(masked)]
    return [("", name) for name, el in model.get("elements", {}).items() if el.get("kind") == "requirement"]


def _find_req(model: dict, target: str) -> tuple[str, str] | None:
    t = target.strip().casefold()
    if not t:
        return None
    for short_name, name in _req_defs(model):
        if (short_name and short_name.casefold() == t) or name.casefold() == t:
            return (short_name, name)
    return None


def _names_element(model: dict, about: str) -> list[str]:
    """The model's names that `about` uses: the phrases that name an element (`battery card`, `C3`), not single
    generic words of its name (`card`)."""
    a = gr.norm(about)
    terms = {t for ts in gr.model_terms(model).values() for t in ts if " " in t or t not in GENERIC}
    return sorted(w for w in terms if len(w) > 1 and re.search(rf"\b{re.escape(w)}\b", a))


def state_block(model_text: str, element: str) -> str | None:
    """The text of state `y` of `state def X`, for `--element X.y` (the model parser keeps no states); None when
    the model has no such state. A snake_case `y` matches the camelCase state too."""
    machine, _, state = element.partition(".")
    m = re.search(rf"^(\s*)state def {re.escape(machine)}\b.*?^\1\}}", model_text, re.M | re.S)
    if not (m and state):
        return None
    names = {state, re.sub(r"_(\w)", lambda x: x.group(1).upper(), state)}
    for name in names:
        s = re.search(rf"^(\s*)state {re.escape(name)}\b(\s*;|\s*\{{.*?^\1\}})", m.group(0), re.M | re.S)
        if s:
            return s.group(0)
    return None


def check(decision: str, item: str, model: dict, wiki_dir: Path | None, element: str = "", source: str = "",
          what: str = "", about: str = "", kind: str = "", req: str = "", passage: str = "") -> str:
    """'' if the reason holds, else why not. Each decision states something the next pass can check.
    `passage` is the wiki text of a requirement item, when known: `not_a_requirement` is refused when it says
    `shall`."""
    els = model["elements"]
    is_req = (kind == "req") or (decision in ("superseded", "not_a_requirement")) or bool(req)
    if is_req:
        if decision in ("modeled", "duplicate"):
            target = (req or element).strip()
            if not target:
                return "--req <ID_OR_NAME> (or --element <ReqName>) is required for a modeled/duplicate requirement"
            if _find_req(model, target) is None:
                return f"`{target}` is not a requirement def (by short name or def name) in the model"
            return ""
        if decision == "superseded":
            path, _, line = source.rpartition(":")
            f = (wiki_dir / path) if wiki_dir and path else None
            if not (f and f.is_file() and line.isdigit()):
                return "--source must be <page>.md:<line> of the wiki"
            lines = f.read_text(encoding="utf-8").splitlines()
            if not 0 < int(line) <= len(lines):
                return f"{path} has no line {line}"
            if not lines[int(line) - 1].strip():
                return f"{source} is a blank line, not a passage"
            return ""
        if decision in ("not_a_requirement", "out_of_scope"):
            if len(gr.norm(about)) < 3:
                return "--about must explain why this is not a requirement or is out of scope"
            if decision == "not_a_requirement" and SHALL.search(passage):
                return SHALL_MSG
            if decision == "out_of_scope":
                hit = _names_element(model, about)
                if hit:
                    return (f"the model has {', '.join(hit[:3])}: a requirement about it is in scope; model it, "
                            "or say it is already there (duplicate)")
            return ""
        if decision == "tbd":
            target = (req or element).strip()
            if "." not in target:
                hit = _find_req(model, target)
                if hit is not None and els.get(hit[1], {}).get("tbd"):
                    return ""
                return f"`{target}` is not a requirement def with a TBD reason"
            el, _, attr = target.partition(".")
            at = els.get(el, {}).get("attrs", {}).get(attr)
            if at is None:
                return f"--element must be Element.attribute of the model; `{target}` is not one"
            return "" if at.get("tbd") and not at.get("value") else f"`{target}` is not a TBD with a reason"
        return f"decision `{decision}` is not valid for a requirement"

    st_block = state_block(model.get("text", ""), element) if "." in element and element.split(".")[0] not in els \
        else None
    if st_block is not None and decision in ("modeled", "duplicate"):
        return ""  # the state is in the model
    if st_block is not None and decision == "tbd":
        return "" if "tbd" in st_block.lower() else f"`{element}` says nothing open: put the TBD and its reason in its doc"
    if decision in ("modeled", "duplicate"):
        el, _, attr = element.partition(".")
        at = els.get(el, {}).get("attrs", {}).get(attr)
        if at is None:
            return (f"--element must be Element.attribute (or StateMachine.state) of the model; `{element}` is "
                    "not one")
        if not at.get("value"):
            return f"`{element}` has no value"
        compact = re.sub(r"[\s,]", "", model["text"].lower())
        if decision == "modeled" and gr.QUANTITY.fullmatch(item.strip()) and \
                re.sub(r"[\s,]", "", item.lower()) not in compact and not gr.numbers(item) & gr.numbers(model["text"]):
            return f"`{item}` is not in the model (as written or as a number)"
        return ""
    if decision == "contradicted":
        path, _, line = source.rpartition(":")
        f = (wiki_dir / path) if wiki_dir and path else None
        if not (f and f.is_file() and line.isdigit()):
            return "--source must be <page>.md:<line> of the wiki"
        lines = f.read_text(encoding="utf-8").splitlines()
        if not 0 < int(line) <= len(lines):
            return f"{path} has no line {line}"
        unit = re.sub(r"[\d\s.,]", "", item).lower()
        other = [q for q in gr.QUANTITY.findall(gr.prose(lines[int(line) - 1]))
                 if re.sub(r"[\d\s.,]", "", q).lower() == unit and gr.numbers(q) != gr.numbers(item)]
        return "" if other else f"{source} states no other value in `{unit or item}`"
    if decision == "not_a_value":
        return "" if what in NOT_A_VALUE else f"--what must be one of {', '.join(NOT_A_VALUE)}"
    if decision == "out_of_scope":
        a = gr.norm(about)
        if len(a) < 3:
            return "--about must say what the item is about (\"ground station dish\", \"launch date\")"
        hit = _names_element(model, about)
        if hit:
            return (f"the model has {', '.join(hit[:3])}: a value about it is in scope; model it (modeled), or say it "
                    f"is already there (duplicate) or contradicted")
        return ""
    if decision == "tbd":
        el, _, attr = element.partition(".")
        if not attr and el in els:  # a whole element left open (`#[sysml::tbd]` on a part)
            return "" if els[el].get("tbd") else f"`{element}` has no #[sysml::tbd] reason"
        at = els.get(el, {}).get("attrs", {}).get(attr)
        if at is None:
            return f"--element must be an element or Element.attribute of the model; `{element}` is neither"
        return "" if at.get("tbd") and not at.get("value") else f"`{element}` is not a TBD with a reason"
    return f"decision must be one of {', '.join(DECISIONS)}"


def decide(log: Path, iid: str, decision: str, element: str = "", note: str = "", known: dict | None = None,
           **reason):
    rec = {"id": iid, "decision": decision, "element": element, "note": note}
    rec.update({k: v for k, v in reason.items() if v})
    if known:
        rec.update({k: known[k] for k in ("type", "item", "path", "line") if k in known})
    with log.open("a", encoding="utf-8") as f:
        f.write(json.dumps(rec) + "\n")


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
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
    dc.add_argument("--id", help="the item's id as harvest.py list prints it; or give --path and --line")
    dc.add_argument("--path", default="", help="the page of the item, as gap_report prints it (`Spec.md`)")
    dc.add_argument("--line", type=int, default=0, help="the item's line on that page")
    dc.add_argument("--decision", required=True, choices=DECISIONS)
    dc.add_argument("--item", required=True, help="the item as listed (`7.2 V`, or a column's header)")
    dc.add_argument("--model", type=Path, required=True, help="the emitted model, to check the reason against")
    dc.add_argument("--wiki", type=Path, help="the wiki (for contradicted / superseded)")
    dc.add_argument("--kind", choices=("value", "name", "req"), default=None,
                    help="item kind (auto-detected if omitted; defaults to value)")
    dc.add_argument("--req", default="", help="modeled / duplicate (--kind req): requirement ID or def name in the model")
    dc.add_argument("--element", default="",
                    help="modeled / duplicate: Element.attribute (or requirement name); tbd: that, or an element")
    dc.add_argument("--source", default="", help="contradicted / superseded: <page>.md:<line> in the wiki")
    dc.add_argument("--what", default="", help=f"not_a_value: one of {', '.join(NOT_A_VALUE)}")
    dc.add_argument("--about", default="", help="out_of_scope / not_a_requirement: what the item is about")
    dc.add_argument("--note", default="")
    a = ap.parse_args()
    if a.cmd == "decide":
        model = gr.parse_model(a.model.read_text(encoding="utf-8"))
        a.item = re.split(r"\s{2,}\(", a.item.strip())[0].strip("`")  # a whole list line pasted: keep the item
        kind = a.kind
        if kind is None:
            if a.req or a.decision in ("superseded", "not_a_requirement"):
                kind = "req"
            elif a.decision in ("modeled", "duplicate") and a.element and "." not in a.element and _find_req(model, a.element):
                kind = "req"
            elif re.match(r"^[A-Z]{2,8}-(?:REQ-)?[A-Z]?\d{2,6}$", a.item) or re.match(r"^[^:\s]+\.md:\d+$", a.item):
                kind = "req"
            else:
                kind = "value"
        if not a.id and not (a.path and a.line):
            if kind != "req":
                raise SystemExit("not logged: give --id, or --path and --line of the item")
            a.id = item_id("", 0, "req:" + gr.norm(a.item))
        why_not = check(a.decision, a.item, model, a.wiki, a.element, a.source, a.what, a.about,
                        kind=kind, req=a.req, passage=item_passage(a.wiki, a.item, a.path, a.line)
                        if kind == "req" else "")
        if why_not:
            raise SystemExit(f"not logged: {why_not}")
        a.id = a.id or item_id(a.path, a.line, a.item)
        known = {"item": a.item, **({"path": a.path, "line": a.line} if a.path else {})}
        if kind in ("req", "name"):
            known["type"] = kind
        decide(a.log, a.id, a.decision, a.element, a.note, known,
               source=a.source, what=a.what, about=a.about, req=a.req)
        print(f"logged {a.id}: {a.decision}")
        return
    items = harvest(a.model, a.wiki, since=a.since, seen=a.seen, log=a.log, passages=a.passage, related=a.related,
                    names=a.names)
    if a.json:
        print(json.dumps(items[:a.top] if a.top else items, indent=1))
        return
    print(f"{len(items)} unmodeled items" + (f", first {a.top}" if len(items) > a.top else "") + ":")
    for it in items[:a.top]:
        if it["type"] == "column":
            print(f"[{it['id']}] column `{it['item']}`  ({it['class']}, {it['rows']} rows mapped"
                  + (f", like {it['attribute']}" if it["attribute"] else "") + f") {it['path']} (line {it['line']}) "
                  f"§ {it['heading']}\n    {it['context'][:300]}")
            continue
        print(f"[{it['id']}] {it['item']}  ({it['type']}, {it['why']}) {it['path']} (line {it['line']}) "
              f"§ {it['heading']}" + (f" (and {it['also']} more passages)" if it["also"] else "")
              + f"\n    \"{it['context'][:220]}\"")


if __name__ == "__main__":
    main()
