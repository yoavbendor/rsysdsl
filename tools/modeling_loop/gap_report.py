#!/usr/bin/env python3
"""Gap report: what an incomplete model is missing, as one ranked queue, from the model and the wiki alone.

Usage: gap_report.py <model.sysml> <wiki dir> [--seen transcript.jsonl ...] [--top N] [--json]

No model calls. Eight finders, each giving gaps of one kind:

  read_unused     a passage the modeler saw (in `--seen` tool results) with a quantity, near a model element's
                  name or on a page the model cites, that no `Source:` quote comes from
  unread_related  a section nobody read that the `Related:` links of cited sections point to, or that names
                  model elements, ranked by link similarity and name hits
  unmodeled_term  a name or identifier frequent in the pages the model cites (and their `Related:` targets)
                  that appears nowhere in the model
  named_value     a passage nobody read that names a model element and states a quantity the model holds nowhere
                  (not as a value in any unit, not outside a `Source:` quote)
  table_value     a value of a table column the model draws on (it names the column or another of its values)
                  that the model lacks
  product_contrast a name on most pages about one product's members and few of the other products' pages that
                  the model lacks: what sets that product apart (product lines)
  open_tbd        a TBD in the model, with the unseen passages most likely to resolve it
  sibling         an attribute kind (the last word of the name: cmMass, roverMass -> mass) most siblings of one
                  role carry with a value, missing on one sibling

Every gap is {kind, score, element, what, evidence: [{path, line, text}]}; scores are comparable within a kind
and scaled to 0..1 across kinds so the queue can be merged. Without `--seen`, read_unused is empty and every
section counts as unread.
"""

from __future__ import annotations

import argparse
from functools import lru_cache
import json
import math
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import wiki_kb  # noqa: E402

# ---------------------------------------------------------------- text normalisation

LINK = re.compile(r"\[\[([^\]|]+)(?:\|([^\]]*))?\]\]")
# a number and its unit; not part of a clock time (`12:00 m`), a longer word (`31 minutes` is not `31 mi`) or an
# id (`39A`: one-letter units need a space, except U, V, W as in `1U`, `7.2V`)
QUANTITY = re.compile(
    r"(?<![\w:.])(?<![A-Za-z]-)(?:-(?=\d))?\b\d[\d,]*(?:\.\d+)?(?:\s?(?:%|percent|°\s?[CF]|°|[kMG]?(?:Wh|Ah|Hz|bps|B|W|V)|"
    r"(?:kg|lb|m|km|ft|L|m\^?3)/(?:s|h|min)|m/s|km/h|ft/s|mAh|KiB|MiB|GiB|TB|km|kg|lbf|lb|ft|mi|deg|kN|MN|mm|cm|µm|um|nm|mg|mA|µA|uA|mV|kV|mW|"
    r"ms|µs|us|ns|Pa|kPa|MPa|GPa|bar|mbar|psi|atm|Nm|N·m|rpm|ppm|dBm|dBi|dB|[kM]?Ω|ohms?|mph|knots|kn|hp|"
    r"kJ|MJ|kWh|J|L|gal|GB|MB|kB|min|hours?|days?|U)|\s(?-i:A|t|m|s|h|N|K|g))(?![A-Za-z]|-\w)", re.I)
STOP = set("""a an the of and or to in on for by with from at as is are was were be been it its this that these
those into over under than then there their which who what when where how not no yes also can may one two three
module feature product mission feat def part core attribute value""".split())


NAME = re.compile(r"\b(?:(?!(?:The|A|An|In|On|At|By|For|From|With|During|After|Before|Each|Every|All|Only|Up|About|Over|Its)\s)[A-Z][a-z]+(?:\s+(?:of\s+)?[A-Z][a-z]+){1,3}|[A-Z]{2,}[A-Z0-9]*(?:-[A-Z0-9]+)*|"
                  r"[A-Z][A-Za-z]*-?\d+[A-Za-z0-9-]*|[A-Z][a-z]+ \d{1,4}[A-Za-z]?)\b")  # names, acronyms, ids, "Flight 15"


def plain(text: str) -> str:
    """Markdown link targets to their labels, markup dropped: what a reader sees."""
    return LINK.sub(lambda m: m.group(2) or m.group(1).split("#")[-1], text).replace("**", "").replace("`", "")


def prose(text: str) -> str:
    """Plain text without URLs and images, for finding quantities and names (a URL holds `3A`, `2Ft`)."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", plain(text))
    return re.sub(r"https?://\S+", " ", text)


def numbers(text: str) -> set[str]:
    return {n.replace(",", "").rstrip("0").rstrip(".") if "." in n else n.replace(",", "")
            for n in re.findall(r"\d[\d,]*(?:\.\d+)?", text)}


def norm(text: str) -> str:
    """Lower case, letters and digits only, single spaces; line-number gutters (`  12| `) removed."""
    text = re.sub(r"(?m)^\s*\d+\|\s?", " ", plain(text))
    return " ".join(re.findall(r"[a-z0-9]+", text.lower()))


def shingles(words: list[str], n: int = 6) -> set[str]:
    return {" ".join(words[i:i + n]) for i in range(max(1, len(words) - n + 1))}


def camel_words(name: str) -> list[str]:
    parts = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])|_", " ", name).split()
    return [p.lower() for p in parts if p]


# ---------------------------------------------------------------- the model

def _mask(text: str):
    """Doc comments and strings out of the way of the brace scanner: (masked text, docs, strings)."""
    docs, strs = [], []

    def doc(m):
        docs.append(m.group(1))
        return f"/*#{len(docs) - 1}*/"

    def string(m):
        strs.append(m.group(1))
        return f'"#{len(strs) - 1}"'
    text = re.sub(r"/\*(.*?)\*/", doc, text, flags=re.S)
    text = re.sub(r'"((?:[^"\\]|\\.)*)"', string, text)
    return text, docs, strs


DEF = re.compile(r"^\s*(?:abstract\s+)?(part|item|port|enum|requirement|action|attribute|occurrence)\s+def\s+(?:<'[^']*'>\s*)?(\w+)"
                 r"(?:\s*:>\s*([\w:, ]+))?")
ATTR = re.compile(r"^\s*attribute\s+(?::>>\s*)?(\w+)\s*(?::\s*[\w:~]+)?\s*(?:(default|=)\s*([^{;]+))?")
# A parameter of an action that says more than its type: `in time : Real default 25.0 [s] { doc ...`
PARAM = re.compile(r"^\s*(?:in|out|inout)\s+(?::>>\s*)?(\w+)\s*(?::\s*[\w:~]+(?:\[[^\]]*\])?)?\s*(?:(default|=)\s*([^{;]+))?")
SOURCE = re.compile(r"Source:\s*(.+?)\s*\(line (\d+)\):\s*\"([^\"]+)\"")


def parse_model(text: str) -> dict:
    """Elements of an emitted model: {name: {kind, role, supers, doc, attrs: {name: {value, sources, tbd}}}}, and
    every `Source:` quote."""
    masked, docs, strs = _mask(text)
    unstr = lambda s: re.sub(r'"#(\d+)"', lambda m: '"' + strs[int(m.group(1))] + '"', s)  # noqa: E731
    undoc = lambda s: re.sub(r"/\*#(\d+)\*/", lambda m: docs[int(m.group(1))], s)  # noqa: E731
    elements, quotes, stack = {}, [], []
    for raw in masked.splitlines():
        line = raw.strip()
        m = DEF.match(line)
        a = ATTR.match(line)
        if not a and stack and stack[-1].get("element", {}).get("kind") == "action" and re.search(r"[={]| default ", line):
            a = PARAM.match(line)
        frame = {"head": line}
        same_line = None  # an attribute whose doc is on its own line: `attribute x ... { doc /* ... */ }`
        if m and line.endswith("{"):
            frame["element"] = elements.setdefault(m.group(2), {
                "kind": m.group(1), "role": "", "supers": [s.strip() for s in (m.group(3) or "").split(",") if s.strip()],
                "attrs": {}, "docs": []})
            frame["docs"] = frame["element"]["docs"]
        elif a and not m:
            in_binding = any(
                s.get("head", "").startswith(("satisfy ", "assert satisfy ", "verify "))
                for s in stack
            )
            el = None if in_binding else next((s["element"] for s in reversed(stack) if s.get("element")), None)
            if el is not None:
                value = unstr(a.group(3).strip()) if a.group(3) else ""
                frame["attr"] = el["attrs"].setdefault(a.group(1), {"value": value, "docs": [], "tbd": ""})
                frame["docs"] = frame["attr"]["docs"]
                same_line = frame["attr"]
        for d in re.findall(r"/\*#(\d+)\*/", line):
            body = docs[int(d)]
            quotes += [(f, int(n), q) for f, n, q in SOURCE.findall(body)]
            if same_line is not None and line.count("{") <= line.count("}"):
                same_line["docs"].append(body)
                continue
            owner = next((s for s in reversed(stack) if s.get("attr") or s.get("element")), None)
            if owner is not None:
                owner.setdefault("docs", []).append(body)
        if "role" in line and stack:
            in_binding = any(
                s.get("head", "").startswith(("satisfy ", "assert satisfy ", "verify "))
                for s in stack
            )
            r = re.search(r'role\s*=\s*"#(\d+)"', line)
            el = None if in_binding else next((s["element"] for s in reversed(stack) if s.get("element")), None)
            if r and el is not None and not el["role"]:
                el["role"] = strs[int(r.group(1))]
        if "reason" in line:
            r = re.search(r'reason\s*=\s*"#(\d+)"', line)
            tgt = next((s for s in reversed(stack) if s.get("attr") or s.get("element")), None)
            if r and tgt is not None:
                (tgt.get("attr") or tgt["element"]).setdefault("tbd", strs[int(r.group(1))])
                if tgt.get("attr"):
                    tgt["attr"]["tbd"] = strs[int(r.group(1))]
        opens, closes = line.count("{"), line.count("}")
        if opens > closes:
            stack.append(frame)
        for _ in range(closes - opens):
            if stack:
                stack.pop()
    for el in elements.values():
        el["doc"] = " ".join(undoc(d) for d in el.pop("docs", []))
        for at in el["attrs"].values():
            at["doc"] = " ".join(at.pop("docs", []))
    return {"elements": elements, "quotes": quotes, "text": undoc(unstr(masked))}


def model_terms(model: dict) -> dict[str, list[str]]:
    """Element name -> the phrases that name it in prose: its split name, acronyms and parenthesised names in its
    doc. Generic words alone are not terms."""
    out = {}
    for name, el in model["elements"].items():
        words = [w for w in camel_words(name) if w not in STOP and not w.isdigit()]
        terms = {" ".join(words)} if words else set()
        if len(words) > 1:
            terms.add(" ".join(words[-2:]))
        doc = re.sub(r"Source:.*", "", el.get("doc", ""))  # the element's own words, not its quotes
        acronyms = {norm(a) for a in re.findall(r"\(([A-Z][A-Za-z0-9-]{1,10})\)", doc)}
        terms |= acronyms
        for name_ in NAME.findall(doc):  # what the doc names: "Flight 15", "Hopper X", "SRU"
            terms.add(norm(name_))
        for n in re.findall(r"\b([A-Z][a-z]+) (\d{1,4})((?:,? (?:and )?\d{1,4})+)", doc):  # "Flight 15, 16 and 17"
            terms |= {f"{n[0].lower()} {k}" for k in re.findall(r"\d+", n[2])}
        out[name] = sorted(t for t in terms if len(t) > 2 or t in acronyms)  # "rf": the doc's own acronym
    return out


# ---------------------------------------------------------------- the wiki and what was seen

def seen_shingles(paths: list[Path]) -> set[str]:
    """6-word shingles of every tool result the modeler got (the loop's transcript.jsonl, or plain text files)."""
    out = set()
    for p in paths:
        text = p.read_text(encoding="utf-8", errors="replace")
        if p.suffix == ".jsonl":
            parts = []
            for ln in text.splitlines():
                try:
                    row = json.loads(ln)
                except ValueError:
                    continue
                if row.get("kind") == "tool_results":
                    parts.append(str(row.get("content", "")))
            text = "\n".join(parts).replace("\\n", "\n")
        out |= shingles(norm(text).split())
    return out


def passage_seen(text: str, seen: set[str]) -> bool:
    sh = shingles(norm(text).split())
    return bool(seen) and sum(s in seen for s in sh) >= max(1, len(sh) // 2)


def line_passages(wiki: wiki_kb.Wiki) -> list[dict]:
    """The wiki's sections with every passage of several source lines (a table, a list) cut into its lines, so a
    table row is one passage, as a citation quotes it."""
    out, cache = [], {}
    for sec in wiki.sections():
        lines = cache.setdefault(sec["path"], (wiki.root / sec["path"]).read_text(encoding="utf-8").splitlines())
        ps = []
        for p in sec["passages"]:
            k, rows = p["line"] - 1, []
            while k < len(lines) and lines[k].strip() and not lines[k].startswith(("Related: ", ">", "#")):
                if not re.fullmatch(r"[|:\- ]+", lines[k].strip()):
                    rows.append({"line": k + 1, "text": lines[k].strip()})
                k += 1
            ps += rows if len(rows) > 1 else [p]
        out.append(dict(sec, passages=ps))
    return out


class Corpus:
    GENERIC = 0.05  # a model term in more than this share of sections (and more than 15) names nothing in particular

    def __init__(self, wiki: wiki_kb.Wiki, model: dict, seen: set[str]):
        self.sections = line_passages(wiki)
        self.model, self.seen = model, seen
        self.terms = model_terms(model)
        texts = [norm(sec["heading"] + " " + sec["text"]) for sec in self.sections]
        n = max(1, len(texts))
        self.idf = {}
        for name, ts in self.terms.items():
            keep = []
            for t in ts:
                df = sum(1 for x in texts if t in x and _word(t).search(x))
                if 0 < df <= max(self.GENERIC * n, 15):
                    keep.append(t)
                    self.idf[t] = math.log(n / df)
            self.terms[name] = keep
        self.quotes = [norm(q) for _, _, q in model["quotes"] if len(norm(q)) >= 8]
        self.model_norm = norm(model["text"])
        self.model_compact = re.sub(r"[\s,]", "", model["text"].lower())
        # values written with a unit constant (`37.0 * WH`) read as the quantity they state (`37wh`)
        self.model_compact += " " + " ".join(f"{float(n):g}{u}" for n, u in re.findall(
            r"(\d+(?:\.\d+)?)\*([a-z%]+)\b", self.model_compact))
        for sec in self.sections:
            sec["key"] = (sec["path"], sec["heading"].strip().casefold())
            for ps in sec["passages"]:
                ps["norm"] = norm(ps["text"])
                ps["cited"] = any(q in ps["norm"] for q in self.quotes)
                ps["seen"] = ps["cited"] or passage_seen(ps["text"], seen)
            sec["cited"] = any(ps["cited"] for ps in sec["passages"])
            sec["seen"] = any(ps["seen"] for ps in sec["passages"])
        cited_pages = {sec["path"] for sec in self.sections if sec["cited"]}  # quotes, not titles: docmem names differ
        for sec in self.sections:
            sec["cited_page"] = sec["path"] in cited_pages
        self.by_key = {}
        for sec in self.sections:
            self.by_key.setdefault(sec["key"], sec)
            self.by_key.setdefault((sec["path"], ""), sec)

    def resolve(self, target: str):
        page, _, heading = target.partition("#")
        heading = heading.split("#")[-1].strip().casefold()
        return self.by_key.get((page + ".md", heading)) or self.by_key.get((page + ".md", ""))

    def name_df(self) -> Counter:
        """Number of sections each name (as NAME finds them, normalised) appears in; kept."""
        if getattr(self, "_name_df", None) is None:
            self._name_df = Counter(t for sec in self.sections for t in {
                norm(n) for ps in sec["passages"] for n in NAME.findall(prose(ps["text"]))})
        return self._name_df

    def term_hits(self, ntext: str) -> list[str]:
        return sorted({name for name, ts in self.terms.items() for t in ts if t in ntext and _word(t).search(ntext)})

    def specificity(self, ntext: str, names=None) -> float:
        """Sum of the idf of the model terms in the text (of the given elements only, if named)."""
        return sum(self.idf[t] for name, ts in self.terms.items() if names is None or name in names
                   for t in ts if t in ntext and _word(t).search(ntext))


@lru_cache(maxsize=None)
def _word(t: str) -> re.Pattern:
    return re.compile(rf"\b{re.escape(t)}\b")


def ev(sec, ps=None) -> dict:
    ps = ps or sec["passages"][0]
    return {"path": sec["path"], "heading": sec["heading"], "line": ps["line"], "text": plain(ps["text"])[:300]}


# ---------------------------------------------------------------- the finders

def read_unused(c: Corpus) -> list[dict]:
    """Seen passages with quantities whose numbers are nowhere in the model; a cited passage counts too (a
    paragraph cited for one value often holds the next one, the miss that read-and-cited hides)."""
    out = []
    for sec in c.sections:
        for ps in sec["passages"]:
            if not ps["seen"]:
                continue
            q = {x.strip() for x in QUANTITY.findall(prose(ps["text"]))
                 if re.sub(r"[\s,]", "", x.lower()) not in c.model_compact}
            if not q:
                continue
            names = c.term_hits(ps["norm"])
            if not names and not sec["cited_page"]:
                continue
            score = min(len(q), 4) * (1 + c.specificity(ps["norm"])) * (1.5 if sec["cited_page"] else 1) \
                * (1.5 if ps["cited"] else 1)
            how = "cited for another value" if ps["cited"] else "seen, not cited"
            out.append({"kind": "read_unused", "score": score, "element": ", ".join(names[:3]), "quantities": sorted(q),
                        "what": f"{how}; not in the model: {', '.join(sorted(q)[:5])}", "evidence": [ev(sec, ps)]})
    return out


SPEC_LINE = re.compile(r"^\s*[A-Za-z][\w ,()/.-]{1,40}:\s*[-~\d]")


def named_value(c: Corpus) -> list[dict]:
    """Passages anywhere in the wiki that name a model element (in the passage, its heading or its page title) and
    state a quantity the model holds nowhere: not as an attribute value (in any unit the truth check converts) and
    not as written outside a `Source:` quote. The value gaps of pages the model never read, which read_unused
    (seen passages only) cannot list. Spec-sheet lines (`Thrust: 3,500 lbf`) and pages the model cites rank first;
    a passage ranks by its most specific name, not by how many generic names it holds."""
    import truth
    bare = re.sub(r"[\s,]", "", re.sub(r'Source:[^"\n]*"[^"]*"', "", c.model["text"]).lower())

    def modeled(q: str, held: list[str]) -> bool:
        """Held by one of the passage's elements (another part's 24 V is not this part's), in a unit of the same
        dimension; or written as is in the model outside a quote."""
        if re.sub(r"[\s,]", "", q.lower()) in bare or not truth.quantities(q):
            return True
        return any(truth.value_in_quote(v, q) for v in held)
    out = []
    for sec in c.sections:
        for ps in sec["passages"]:
            text = prose(ps["text"])
            if ps["seen"] or ps["cited"] or text.count("|") > 3 or '"header"' in ps["text"]:
                continue  # read_unused and table_value list those
            ctx = f"{norm(sec['path'][:-3])} {norm(sec['heading'])} {ps['norm']}"  # a spec line names its heading
            names = c.term_hits(ctx)
            if not names:
                continue
            held = [v for n in names for v in held_for(c, n)]
            q = sorted({x.strip() for x in QUANTITY.findall(text) if not modeled(x.strip(), held)})
            if not q:
                continue
            best = max((c.idf.get(t, 0) for n in names for t in c.terms[n] if t in ctx and _word(t).search(ctx)),
                       default=0)
            spec = len(text) < 160 and SPEC_LINE.match(text)  # `Thrust: 3,500 lbf`, a spec sheet's line
            score = min(len(q), 3) * (1 + best) * (2 if sec["cited_page"] else 1) * (2 if spec else 1)
            vision = " (AI-generated description of a figure: check the figure, or hold it as a TBD)" \
                if sec.get("vision") else ""
            out.append(old_revision({"kind": "named_value", "score": score / (2 if vision else 1),
                        "element": ", ".join(names[:3]), "quantities": q,
                        "what": f"names {', '.join(names[:3])}; not in the model: {', '.join(q[:5])}{vision}",
                        "evidence": [ev(sec, ps)]}, sec))
    return one_copy(c, out)


def held_values(c: Corpus, element: str | None = None) -> list[str]:
    """The model's attribute values as written (`12.0 [kg]`), of one element or all."""
    els = [c.model["elements"][element]] if element else c.model["elements"].values()
    return [str(at["value"]) for el in els for at in el.get("attrs", {}).values() if at.get("value")]


def _cells(text: str) -> list[str]:
    return [x.strip() for x in prose(text).strip().strip("|").split("|")]


def pipe_table_values(c: Corpus) -> list[dict]:
    """Numeric cells of markdown tables (`| Mass | 12 kg | 40 kg |`) the model holds nowhere, on the element a column
    header names (a product, a part), else the one the row label, heading or page names. named_value skips table
    lines and table_value reads categorical columns only: without this, a spec table on a page the model never cited
    is invisible. Each table of a section (a run of consecutive table lines) is read with its own header."""
    out = []
    for sec in c.sections:
        rows = [ps for ps in sorted(sec["passages"], key=lambda p: p["line"]) if prose(ps["text"]).lstrip().startswith("|")]
        tables, run = [], []
        for ps in rows:
            gap = 2 if len(run) == 1 else 1  # the `|---|` line under a header is not a passage
            if run and ps["line"] - run[-1]["line"] > gap:
                tables.append(run)
                run = []
            run.append(ps)
        tables.append(run)
        for table in tables:
            if len(table) >= 2:
                out += _table_values(c, sec, table)
    return one_copy(c, out)


INDEX_HEADER = re.compile(r"^(?:[A-Z]{1,2} — )?(?:row|#|no\.?|nr\.?|pos\.?|item)$", re.I)


def _index_columns(header: list[str], body: list[list[str]]) -> set[int]:
    """Columns that only number the rows: docmem's `Row`, a BOM's `Item`, `#`."""
    out = set()
    for k, h in enumerate(header):
        vals = [r[k] for r in body if k < len(r) and r[k]]
        if INDEX_HEADER.match(h.strip()) and all(re.fullmatch(r"\d+", v) for v in vals):
            out.add(k)
    return out


def _row_element(c: Corpus, cells: list[str], label_k: int, naming: list[int], page_ctx: str) -> str | None:
    """The row label's element, else the first naming cell's (its rating stripped: `Pump controller, 24 V`), else
    the heading's or page's."""
    hits = c.term_hits(norm(cells[label_k])) if label_k < len(cells) else []
    for k in naming:
        if hits:
            break
        if k < len(cells) and cells[k]:
            hits = c.term_hits(norm(QUANTITY.sub(" ", cells[k])))
    return (hits or c.term_hits(page_ctx) or [None])[0]


def held_for(c: Corpus, el: str) -> list[str]:
    """The values the element and its specialisation ancestors hold."""
    out, todo, seen = [], [el], set()
    while todo:
        e = todo.pop()
        if e in seen or e not in c.model["elements"]:
            continue
        seen.add(e)
        out += held_values(c, e)
        todo += [s.split("::")[-1] for s in c.model["elements"][e].get("supers", [])]
    return out


def _table_values(c: Corpus, sec: dict, table: list[dict]) -> list[dict]:
    import truth
    header = _cells(table[0]["text"])
    body = [(ps, _cells(ps["text"])) for ps in table[1:] if not set(prose(ps["text"])) <= set("|-: ")]
    index = _index_columns(header, [cells for _, cells in body])
    label_k = next((k for k in range(len(header)) if k not in index), 0)
    col_el = [(c.term_hits(norm(h)) or [None])[0] for h in header]
    # an interface table (`| Signal | From | To | Rate |`) or a parts list (`| Item | Description | Mass |`) names
    # its rows' elements in cells
    naming = [k for k, h in enumerate(header) if k not in index and k != label_k
              and (INTERFACE_COLUMN.search(h) or PART_COLUMN.search(h))]
    if any(INTERFACE_COLUMN.search(h) for h in header):
        naming = [k for k in range(len(header)) if k not in index and k != label_k]
    page_ctx = norm(f"{sec['path'][:-3]} {sec['heading']}")
    out = []
    for ps, cells in body:
        if ps["cited"] or not cells:
            continue
        row_el = _row_element(c, cells, label_k, naming, page_ctx)
        for k, cell in enumerate(cells):
            el = (col_el[k] if k < len(col_el) else None) or row_el
            if k in index or k == label_k or not el:
                continue
            dur = DURATION.search(cell)  # `04 h, 36 m, 24 s` is one time, not hours plus metres
            qs = [dur.group(0)] if dur else [x.strip() for x in QUANTITY.findall(cell)]
            held = held_for(c, el)
            new = [q for q in qs if not any(truth.value_in_quote(v, q) for v in held)]
            if not new:
                continue
            label = cells[label_k] if label_k < len(cells) and cells[label_k] else "value"
            column = header[k] if k < len(header) and header[k] else ""  # the variant, or the quantity's name
            where = f"table row '{label}'" + (f", column '{column}'," if column else "")
            out.append(old_revision({"kind": "pipe_table", "score": (2 if sec["cited_page"] else 1) * (1 + len(new) / 2),
                                     "element": el, "quantities": new,
                                     "what": f"{where} gives {el}: {', '.join(new)}; not in the model",
                                     "evidence": [ev(sec, ps)]}, sec))
    return out


# the columns of an interface table (an ICD's signal list): its rows name their elements in cells
PART_COLUMN = re.compile(r"\b(description|part|component|equipment|device|unit name|name)\b", re.I)
INTERFACE_COLUMN = re.compile(r"\b(from|to|source|destination|sender|receiver|producer|consumer|transmitter)\b", re.I)
DURATION = re.compile(r"\d+\s*(?:h|hr|d)\b[ ,]*\d+\s*(?:m|min)\b(?:[ ,]*\d+\s*s\b)?")
GENERIC_ATTR = {"min", "max", "nominal", "total", "value", "rated", "typical"}


def _attr_source(at: dict) -> tuple[str, int] | None:
    m = re.search(r"Source:\s*([^\n(]+?\.md)\s*\(line (\d+)\)", at.get("doc", "") or "")
    return (m.group(1).strip(), int(m.group(2))) if m else None


def _rounded(model_si: float, q_si: float, q_text: str) -> bool:
    """A quote that states the model's value rounded (`about 12 kg` for 12.2 kg, `1.5 m` for 1.524 m)."""
    digits = len(re.sub(r"\D", "", re.match(r"-?[\d,.]+", q_text.strip()).group(0).rstrip("0").replace(".", "")))
    return digits <= 2 and abs(model_si - q_si) <= 0.05 * abs(model_si)


def conflicts(c: Corpus) -> list[dict]:
    """A sentence that names an element and one of its attributes, names no other element, and states close after
    the attribute a value of the same dimension that is not the model's (nor the model's rounded): two sources
    disagree (a spec and an ICD). The model should hold the conflict as a TBD citing both, not silently keep one
    value or add a second attribute."""
    import truth
    out = []
    for name, el in c.model["elements"].items():
        for attr, at in el.get("attrs", {}).items():
            value, src = str(at.get("value") or ""), _attr_source(at)
            vu, v = truth.model_unit(value), truth.value_number(value)
            words = [w for w in camel_words(attr) if len(w) > 2 and w not in GENERIC_ATTR and w not in STOP]
            if not vu or v is None or not src or not words:
                continue
            for sec in c.sections:
                if sec.get("revision"):  # a superseded or draft revision disagrees with the current one by design
                    continue
                for ps in sec["passages"]:
                    if (sec["path"], ps["line"]) == src or name not in c.term_hits(ps["norm"]):
                        continue
                    hit = _conflict_in(c, name, words, value, truth._si(v, vu), vu, prose(ps["text"]))
                    if hit:
                        out.append({"kind": "conflict", "score": 3.0, "element": name, "quantities": hit,
                                    "what": f"{name}.{attr} is {value} from {src[0]} (line {src[1]}); this passage "
                                            f"says {', '.join(hit)}: hold both as a TBD citing both, or show why one "
                                            "is about something else",
                                    "evidence": [ev(sec, ps)]})
    return one_copy(c, out)


def copy_group(c: Corpus) -> dict[str, str]:
    """{page: the first page of its document}: docmem's `same_as` pages (one document as PDF and HTML) are one."""
    out = {}
    for sec in c.sections:
        out.setdefault(sec["path"], min([sec["path"], *sec.get("same_as", [])]))
    return out


def one_copy(c: Corpus, items: list[dict]) -> list[dict]:
    """The items of one document saved in several formats, once: the first copy's."""
    group, first, out = copy_group(c), {}, []
    for g in items:
        path = g["evidence"][0]["path"]
        key = (group.get(path, path), g["kind"], g["element"], tuple(g.get("quantities") or ()))
        if first.setdefault(key, path) == path:  # another copy's item is dropped; one page's repeats are kept
            out.append(g)
    return out


def old_revision(g: dict, sec: dict) -> dict:
    """An item from a superseded or draft revision ranks below the current documents' and says so."""
    if sec.get("revision"):
        g["score"] /= 4
        g["what"] += f" (from a {sec['revision']} revision: check the current document)"
    return g


def _conflict_in(c: Corpus, name: str, words: list[str], value: str, v_si: float, vu: tuple, text: str) -> list[str]:
    import truth
    out = []
    for sent in re.split(r"(?<=[.;!?])\s+", text):
        ns = norm(sent)
        if c.term_hits(ns) != [name] or not all(_word(w).search(ns) for w in words):
            continue
        low = sent.lower()
        at = max(low.rfind(w) for w in words)  # values stated close after the attribute's word
        for m in QUANTITY.finditer(sent):
            if not 0 <= m.start() - at <= 25:  # `mass of 12 kg`, `mass: 14 kg`; not a later clause
                continue
            q = m.group(0).strip()
            qs = truth.quantities(q)
            if not qs or not qs[0][1] or qs[0][1][0] != vu[0] or truth.value_in_quote(value, q):
                continue
            if not _rounded(v_si, truth._si(qs[0][0], qs[0][1]), q):
                out.append(q)
    return out


CELL = re.compile(r'"value":\s*"([^"]*)",\s*"header":\s*"([^"]*)"|(?:^|;\s*)([A-Za-z][\w .()/-]{0,30}):\s*([^;|]{1,60})')
ROW = re.compile(r'"header":|^[^;]{1,80}:[^;]+;[^;]{1,80}:')  # a JSON row, or a `Key: value; Key: value` row
NOT_COLUMNS = {"source", "sources", "note", "notes", "ref", "refs", "remarks", "see also", "references"}


def table_values(c: Corpus) -> list[dict]:
    """Categorical table columns the model draws on (it names the column or one of its values) whose other values
    are not in the model: a part, a variant or a setting it has not got (a board's `processor: m4`)."""
    cols = defaultdict(lambda: defaultdict(list))
    for sec in c.sections:
        for ps in sec["passages"]:
            if not ROW.search(ps["text"]):
                continue
            for m in CELL.finditer(ps["text"]):
                value, header = (m.group(1), m.group(2)) if m.group(2) is not None else (m.group(4), m.group(3))
                value = plain(value).strip()
                if value and not re.fullmatch(r"[\d\s.,:%x+-]+|0x[0-9a-f]+|true|false|none|-", value, re.I):
                    cols[(sec["path"], header.strip().lower())][value].append((sec, ps))
    out = []
    for (path, header), vals in cols.items():
        rows = sum(len(w) for w in vals.values())
        if not 2 <= len(vals) <= 20 or header in NOT_COLUMNS or len(vals) > 0.6 * rows:  # ids repeat nothing
            continue
        has = [v for v in vals if norm(v) and re.search(rf"\b{re.escape(norm(v))}\b", c.model_norm)]
        named = re.search(rf"\b{re.escape(norm(header))}\b", c.model_norm) if norm(header) else None
        if not has and not named:
            continue
        for v, where in vals.items():
            words = {w for w in norm(v).split() if not w.isdigit()}
            if v in has or len(norm(v)) < 3 or (words and all(re.search(rf"\b{w}\b", c.model_norm) for w in words)):
                continue
            sec, ps = where[0]
            out.append({"kind": "table_value", "score": len(where) * (2 if has else 1), "element": "", "item": v,
                        "what": f"`{header}` = `{v}` in {len(where)} rows of {path}; the model has "
                                f"{', '.join(has[:3]) or 'the column'} but not this value",
                        "evidence": [ev(sec, ps)]})
    return out


def unread_related(c: Corpus) -> list[dict]:
    via = {}
    for sec in c.sections:
        if not (sec["cited"] or sec["seen"]):
            continue
        for target, sim in sec["related"]:
            t = c.resolve(target)
            if t is not None and not t["seen"]:
                w = sim * (1.0 if sec["cited"] else 0.7)
                if w > via.get(id(t), (0,))[0]:
                    via[id(t)] = (w, f'{sec["title"]} › {sec["heading"]}')
    out = []
    for sec in c.sections:
        if sec["seen"]:
            continue
        ntext = norm(sec["heading"] + " " + sec["text"])
        names = c.term_hits(ntext)
        link, src = via.get(id(sec), (0.0, ""))
        if not link and len(names) < 2:
            continue
        score = 4 * link + 0.2 * min(c.specificity(ntext), 15) + (0.5 if sec["cited_page"] else 0)
        what = (f"unread; Related from {src} ({link:.2f})" if link else "unread") + (
            f"; names {', '.join(names[:4])}" if names else "")
        out.append({"kind": "unread_related", "score": score, "element": ", ".join(names[:3]), "what": what,
                    "evidence": [ev(sec)]})
    return out


TERM = NAME


def unmodeled_terms(c: Corpus) -> list[dict]:
    about = {t for ts in c.terms.values() for t in ts}  # pages titled by a model term: "Flight 15.md"
    relevant = [s for s in c.sections if s["cited"] or norm(s["title"]) in about]
    keys = {id(s) for s in relevant}
    for s in list(relevant):
        for target, _ in s["related"]:
            t = c.resolve(target)
            if t is not None and id(t) not in keys:
                keys.add(id(t))
                relevant.append(t)
    # names in sentences only: menus and link lists repeat on every page of a site and name nothing modeled
    terms_of = lambda sec: {t for ps in sec["passages"] if len(prose(ps["text"]).split()) >= 8  # noqa: E731
                            for t in TERM.findall(prose(ps["text"]))}
    tf, where = Counter(), {}
    for sec in relevant:
        for term in terms_of(sec):
            tf[term] += 1
            where.setdefault(term, (sec, next(ps for ps in sec["passages"] if term in prose(ps["text"])
                                             and len(prose(ps["text"]).split()) >= 8)))
    df = Counter()
    for sec in c.sections:
        for term in terms_of(sec) & set(tf):
            df[term] += 1
    n = max(1, len(c.sections))
    out = []
    for term, k in tf.items():
        t = norm(term)
        if k < 2 or len(t) < 3 or t in STOP or df[term] > max(Corpus.GENERIC * n, 15) \
                or re.search(rf"\b{re.escape(t)}\b", c.model_norm):
            continue
        score = k * math.log(n / max(1, df[term]))
        if score <= 0:
            continue
        sec, ps = where[term]
        out.append({"kind": "unmodeled_term", "score": score, "element": "", "item": term, "what": f"`{term}`: in {k} "
                    f"sections of cited, related or named pages, {df[term]} sections overall, not in the model", "evidence": [ev(sec, ps)]})
    return out


def product_contrast(c: Corpus) -> list[dict]:
    """Names on most pages about one product's members (pages titled by its doc's names: LongTrip's "Flight 15",
    "Flight 16", "Flight 17") and on few pages of the other products, that the model lacks: what sets that
    product apart and is not modeled yet (a surface rover unit, an instrument bay)."""
    pages = defaultdict(list)  # page path -> its sections
    for sec in c.sections:
        pages[sec["path"]].append(sec)
    title = {p: norm(secs[0]["title"]) for p, secs in pages.items()}
    members = {}
    for name, el in c.model["elements"].items():
        if el["role"] == "product":
            ps = [p for p in pages if title[p] in c.terms.get(name, [])]
            if ps:  # a product with one member page can show nothing shared, only that page's own trivia
                members[name] = ps
    if len(members) < 2:
        return []
    names_on = {}
    for ps in members.values():
        for p in ps:
            names_on[p] = {t for sec in pages[p] for x in sec["passages"] if len(prose(x["text"]).split()) >= 8
                           for t in NAME.findall(prose(x["text"]))}
    out = []
    for prod, ps in members.items():
        if len(ps) < 2:
            continue
        others = [p for o, ops in members.items() if o != prod for p in ops if p not in ps]
        cand = Counter(t for p in ps for t in names_on[p])
        for term, k in cand.items():
            t = norm(term)
            share = k / len(ps)
            other = sum(term in names_on[p] for p in others) / max(1, len(others))
            if share < 0.6 or other > 0.34 or len(t) < 3 or t in STOP or title.get(t) or any(
                    t == norm(x) for x in c.terms.get(prod, [])) or re.search(rf"\b{re.escape(t)}\b", c.model_norm):
                continue
            sec, x = next((sec, x) for p in ps for sec in pages[p] for x in sec["passages"]
                          if term in prose(x["text"]) and len(prose(x["text"]).split()) >= 8)
            out.append({"kind": "product_contrast", "score": (share - other) * (1 + share * len(ps)), "element": prod,
                        "item": term,
                        "what": f"`{term}` on {k} of {len(ps)} pages about {prod} and {other:.0%} of the other "
                                f"products' pages; not in the model", "evidence": [ev(sec, x)]})
    return out


def open_tbds(c: Corpus) -> list[dict]:
    out = []
    for name, el in c.model["elements"].items():
        if el["kind"] != "part" and not el["role"]:
            continue
        # an attribute with a value is not open, whatever TBD block it carries (a `custom_unit` marker on `2.6 Ah`)
        items = [(a, at) for a, at in el["attrs"].items() if at.get("tbd") and not at.get("value")]
        if el.get("tbd"):
            items.append(("", {"tbd": el["tbd"]}))
        for attr, at in items:
            want = [w for w in camel_words(attr) if w not in STOP]
            cands = []
            for sec in c.sections:
                for ps in sec["passages"]:
                    if ps["cited"]:
                        continue
                    spec = c.specificity(ps["norm"], {name})
                    if spec and (not want or any(w in ps["norm"] for w in want)) and QUANTITY.search(prose(ps["text"])):
                        short = 1.0 if len(ps["text"]) < 600 else 0.5
                        cands.append((spec * short + (0.5 if sec["cited_page"] else 0), sec, ps))
            cands.sort(key=lambda x: -x[0])
            out.append({"kind": "open_tbd", "score": 1.0 + 0.2 * min(len(cands), 5), "element": name,
                        "what": f"TBD {name}.{attr or '(element)'}: {at['tbd']}",
                        "evidence": [ev(s, p) for _, s, p in cands[:3]]})
    return out


def siblings(c: Corpus) -> list[dict]:
    groups = defaultdict(list)
    for name, el in c.model["elements"].items():
        if el["kind"] == "part" and el["role"] in ("module", "product", "feature"):
            groups[el["role"]].append(name)
    out = []
    for role, names in groups.items():
        if len(names) < 3:
            continue
        kinds = {n: {camel_words(a)[-1] for a, at in c.model["elements"][n]["attrs"].items() if at["value"]}
                 for n in names}
        count = Counter(k for ks in kinds.values() for k in ks)
        for k, have in count.items():
            if have < 2 or have / len(names) < 0.5 or have == len(names):
                continue
            for n in names:
                if k not in kinds[n]:
                    out.append({"kind": "sibling", "score": have / len(names), "element": n,
                                "what": f"{have} of {len(names)} {role}s carry a `{k}` value; {n} does not",
                                "evidence": []})
    return out


FINDERS = (conflicts, read_unused, named_value, pipe_table_values, table_values, product_contrast, unread_related, unmodeled_terms, open_tbds, siblings)


def drop_decided(gaps: list[dict], log: Path | None) -> list[dict]:
    """Leave out what the outcome log (harvest.py decide; the project's gap_decisions.jsonl) settled: a quantity of
    a passage (any value finder), or a name anywhere."""
    import harvest
    decided = harvest.read_log(log)
    if not decided:
        return gaps
    # a name or a column decided with `decide --item "<as gap_report prints it>"` (no `type`), wherever it appears
    named = {norm(d["item"]) for d in decided.values() if d.get("item") and d.get("decision") != "modeled"
             and not QUANTITY.fullmatch(d["item"].strip())}
    out = []
    for g in gaps:
        e = g["evidence"][0] if g["evidence"] else None
        if g["kind"] in ("read_unused", "named_value", "pipe_table", "conflict") and e and g.get("quantities"):
            left = [q for q in g["quantities"] if harvest.item_id(e["path"], e["line"], q) not in decided]
            if not left:
                continue
            if len(left) < len(g["quantities"]):
                g["what"] = re.sub(r"not in the model: .*", "not in the model: " + ", ".join(left[:5]), g["what"])
                g["quantities"] = left
        if g["kind"] in ("unmodeled_term", "product_contrast", "table_value") and (
                "name:" + norm(g["item"]) in decided or norm(g["item"]) in named
                or (e and harvest.item_id(e["path"], e["line"], g["item"]) in decided)):
            continue
        out.append(g)
    return out


def harvest_first(model_path: Path, wiki_dir: Path, since: Path, log: Path | None) -> list[dict]:
    """The items of the passages a fill just cited (and their sections), as gaps ahead of the rest: the cheapest
    facts there are, read a moment ago."""
    import harvest
    items = harvest.harvest(model_path, wiki_dir, since=since, log=log)
    return [{"kind": "harvest", "score": 1.0 + it["priority"] / 10, "rank_in_kind": i + 1, "element": ", ".join(it["names"]),
             "item": it["item"], "id": it["id"],
             "what": f"from the fill: [{it['id']}] `{it['item']}` ({it['type']}, {it['why']}) not in the model",
             "evidence": [{"path": it["path"], "heading": it["heading"], "line": it["line"], "text": it["context"]}]}
            for i, it in enumerate(items)]


def report(model_path: Path, wiki_dir: Path, seen: list[Path], log: Path | None = None,
           since: Path | None = None) -> list[dict]:
    model = parse_model(model_path.read_text(encoding="utf-8"))
    c = Corpus(wiki_kb.Wiki(wiki_dir), model, seen_shingles(seen))
    gaps = []
    for finder in FINDERS:
        found = sorted(drop_decided(finder(c), log), key=lambda g: -g["score"])
        top = found[0]["score"] if found else 1
        for rank, g in enumerate(found):
            g["rank_in_kind"] = rank + 1
            g["score"] = round(g["score"] / top, 3)
        gaps += found
    # merge: interleave the kinds by their scaled score, so no finder's long tail buries another's head
    gaps = sorted(gaps, key=lambda g: (-g["score"], g["rank_in_kind"]))
    return (harvest_first(model_path, wiki_dir, since, log) if since else []) + gaps


VALUE_KINDS = ("conflict", "read_unused", "named_value", "pipe_table", "table_value", "sibling", "open_tbd", "harvest")


def main():
    import signal
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)  # `| head` ends the output quietly
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--seen", type=Path, nargs="*", default=[])
    ap.add_argument("--top", type=int, default=30)
    ap.add_argument("--log", type=Path, help="outcome log (harvest.py decide): decided items are left out")
    ap.add_argument("--since", type=Path, help="the model before the last fill: its new citations' items go first")
    ap.add_argument("--values", action="store_true", help="value gaps only (read_unused, named_value, table_value, "
                    "sibling, open_tbd)")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    gaps = report(a.model, a.wiki, a.seen, a.log, a.since)
    if a.values:  # values the wiki states first; open TBDs and sibling hints after them
        gaps = sorted((g for g in gaps if g["kind"] in VALUE_KINDS),
                      key=lambda g: (g["kind"] in ("sibling", "open_tbd"), -g["score"], g["rank_in_kind"]))
    if a.json:
        print(json.dumps(gaps[:a.top] if a.top else gaps, indent=1))
        return
    by = Counter(g["kind"] for g in gaps)
    print(f"{len(gaps)} gaps: " + ", ".join(f"{k} {v}" for k, v in by.items()) + "\n")
    for g in gaps[:a.top]:
        print(f"[{g['kind']} {g['score']:.2f}] {g['what']}" + (f"  ({g['element']})" if g["element"] else ""))
        for e in g["evidence"][:1]:
            print(f"    {e['path']} (line {e['line']}) § {e['heading']}: {e['text'][:160]}")


if __name__ == "__main__":
    main()
