"""Tables in the wiki as records, mapped onto the model and judged by column, not by cell.

A table row is one entity and each cell a fact about it (row, column, value). A modeler decides a whole column at
once ("per-flight launch dates are not in a mission-type model"), so the harvest asks one question per column:

  distinguishing  the same within each product's rows, different between products: what sets products apart
                  (a `Rocket` column: Hopper on the short trips, Leaper on the long ones; a board's `processor`)
  constant        one value on every mapped row: a core value
  per_row         differs within one product's rows (dates, crews, serials): out of scope for a type-level model,
                  so it is left out, unless a model attribute already names the column
  unmapped        no row maps to a model element; left out

Row formats read: `Key: value; Key: value` lines (Wikipedia tables), JSON cell rows (`"value": ..., "header": ...`,
CSV files) and markdown pipe tables (`| a | b |`, header row first). Rows map to elements through the model's terms
(an element whose doc names "Flight 15" gets the "Flight 15" row), columns to attributes through their words.
"""

from __future__ import annotations

import json
import re
from collections import defaultdict

import gap_report as gr

KV_PART = re.compile(r"^\s*([A-Za-z][^:;|]{0,40}):\s?(.*)$")
MARKUP = re.compile(r"^\d+(?:x\d+)?px\b|^alt=|\bframeless\b|^center\b")
JSON_CELL = re.compile(r'"value":\s*"((?:[^"\\]|\\.)*)",\s*"header":\s*"((?:[^"\\]|\\.)*)"')


def parse_row(text: str) -> dict | None:
    """{header: value} of a `Key: value; ...` line or a JSON cell row; None if the line is not a row."""
    if '"header"' in text:
        cells = {h: json.loads(f'"{v}"') for v, h in JSON_CELL.findall(text)}
        return cells if len(cells) >= 2 else None
    cells, last = {}, None
    for part in re.split(r";\s+", text):
        m = KV_PART.match(part)
        if m and not re.search(r"\]\(|\[\[", m.group(1)):
            last = m.group(1).strip()
            cells[last] = gr.plain(m.group(2)).strip(" |")
        elif last is None and len(part) <= 6:      # a leading row number ("1; Portrait: ...")
            cells["#"] = part.strip()
        elif last is not None:                     # a value that itself holds "; "
            cells[last] = (cells[last] + "; " + gr.plain(part)).strip(" ;|")
        else:
            return None
    return cells if sum(h != "#" for h in cells) >= 3 else None


def pipe_cells(text: str) -> list[str]:
    return [gr.plain(x.replace("\x00", "|")).strip()
            for x in text.replace("\\|", "\x00").strip().strip("|").split("|")]


def section_tables(sec: dict) -> list[dict]:
    """Tables of one section: runs of row passages with mostly the same headers. Each is
    {path, heading, headers, rows: [{line, cells}]}."""
    tables, cur, pipe_head = [], None, None

    def close():
        nonlocal cur
        if cur and len(cur["rows"]) >= 2:
            tables.append(cur)
        cur = None

    for ps in sec["passages"]:
        text = ps["text"]
        if text.lstrip().startswith("|"):
            cells = pipe_cells(text)
            if pipe_head is None or len(cells) != len(pipe_head):
                close()
                pipe_head = cells
                cur = {"path": sec["path"], "heading": sec["heading"], "headers": cells, "rows": []}
                continue
            row = dict(zip(pipe_head, cells))
        else:
            pipe_head = None
            row = parse_row(text)
            if row is None:
                close()
                continue
            if cur is not None and len(set(row) & set(cur["headers"])) < max(2, len(row) // 2):
                close()
            if cur is None:
                cur = {"path": sec["path"], "heading": sec["heading"], "headers": list(row), "rows": []}
            cur["headers"] += [h for h in row if h not in cur["headers"]]
        cur["rows"].append({"line": ps["line"], "cells": row})
    close()
    return tables


def key_column(table: dict) -> str:
    """The column that names the row: the first whose values are mostly distinct and not just numbers."""
    rows = table["rows"]
    for h in table["headers"]:
        vals = [r["cells"].get(h, "") for r in rows]
        named = [v for v in vals if re.search(r"[A-Za-z]", v)]
        if len(named) >= 0.8 * len(rows) and len(set(named)) >= 0.8 * len(named):
            return h
    return table["headers"][0]


def row_elements(c: gr.Corpus, table: dict) -> dict[int, str]:
    """Row line -> the model element the row is about, by the row's key cell (one element, the most specific)."""
    key = key_column(table)
    out = {}
    for r in table["rows"]:
        name = gr.norm(r["cells"].get(key, ""))
        if len(name) < 4 or not re.search(r"[a-z]{2}", name):   # "8", "No." name nothing on their own
            continue
        hits = [(len(t), el) for el, ts in c.terms.items() for t in ts
                if t == name or len(t) >= 6 and re.fullmatch(rf"{re.escape(t)}\b.*", name)]
        if hits:
            out[r["line"]] = max(hits)[1]
    return out


def column_attribute(c: gr.Corpus, header: str, elements: set[str], exact: bool = False) -> str:
    """`Element.attr` whose name words cover the header's words, among the elements the rows map to (or any).
    exact: the words must be the same (a per-row `Crew` column of names is not `crewSize`)."""
    words = {w for w in gr.norm(header).split() if w not in gr.STOP and len(w) > 1}
    if not words:
        return ""
    for scope in (elements, set(c.model["elements"])):
        for el in sorted(scope):
            for a in c.model["elements"].get(el, {}).get("attrs", {}):
                aw = set(gr.camel_words(a))
                if aw == words or not exact and (words <= aw or (aw - {"count"}) and (aw - {"count"}) <= words):
                    return f"{el}.{a}"
    return ""


def classify(table: dict, rows_to: dict[int, str], header: str) -> tuple[str, dict[str, list[str]]]:
    """(class, {element: its rows' values}) of one column over the rows mapped to model elements."""
    by = defaultdict(list)
    for r in table["rows"]:
        el = rows_to.get(r["line"])
        v = r["cells"].get(header, "").strip()
        if el and v and not MARKUP.search(v):
            by[el].append(v)
    if not by:
        return "unmapped", {}
    if any(len(set(vs)) > 1 for vs in by.values()):
        return "per_row", dict(by)
    distinct = {vs[0] for vs in by.values()}
    if len(distinct) == 1:
        return ("constant" if len(by) > 1 or len(table["rows"]) == 1 else "per_row"), dict(by)
    if len(by) == 1:
        return "per_row", dict(by)
    return "distinguishing", dict(by)


def column_items(c: gr.Corpus, table: dict) -> list[dict]:
    """One item per column worth a decision: distinguishing or constant columns the model lacks, and per-row
    columns the model already has an attribute for."""
    rows_to = row_elements(c, table)
    key = key_column(table)
    els = c.model["elements"]  # a value is modeled when an attribute holds it or an element is named for it
    code = gr.norm(" ".join([at["value"] for e in els.values() for at in e["attrs"].values()]
                            + [" ".join(gr.camel_words(n)) for n in els]))
    out = []
    for h in table["headers"]:
        if h == key:
            continue
        cls, by = classify(table, rows_to, h)
        if cls == "unmapped":
            continue
        attr = column_attribute(c, h, set(by), exact=cls == "per_row")
        values = {v for vs in by.values() for v in vs}
        modeled = all(re.search(rf"\b{re.escape(gr.norm(v))}\b", code) for v in values if gr.norm(v))
        if modeled or (cls == "per_row" and not attr):
            continue
        summary = "; ".join(f"{el} = {', '.join(sorted(set(vs)))[:60]}" for el, vs in sorted(by.items()))
        first = next(r for r in table["rows"] if r["line"] in rows_to and r["cells"].get(h))
        out.append({"type": "column", "item": h, "class": cls, "attribute": attr, "path": table["path"],
                    "heading": table["heading"], "line": first["line"], "rows": len(by),
                    "context": f"{cls} column `{h}` (key `{key}`): {summary}"[:400]})
    return out


def all_tables(c: gr.Corpus) -> list[dict]:
    if getattr(c, "_tables", None) is None:
        c._tables = [t for sec in c.sections for t in section_tables(sec)]
    return c._tables


def table_of(c: gr.Corpus, path: str, line: int) -> dict | None:
    return next((t for t in all_tables(c) if t["path"] == path and any(r["line"] == line for r in t["rows"])), None)
