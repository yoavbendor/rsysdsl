#!/usr/bin/env python3
"""What requirements the sources state that the model does not have yet.

Scans every wiki section and passage (via wiki_kb.Wiki + gap_report.Corpus) for two kinds of requirement
candidates:
  1. Work-item / Polarion / Spec IDs (e.g. `SYS-REQ-001`, `NVWK-10054`, `FRS-13.2.2.3`, `[SRS015]`; a project
     sets its own with `--id-pattern` or `req_id_patterns` in config.json), filtering out standard/spec/date
     prefixes (`ISO-`, `IEC-`, `IEEE-`, `SAE-`, `MIL-`, `RFC-`, `UTF-`, `SHA-`, `REV-`), grouped by `(id, path)`.
  2. Unnumbered obligation passages (at least 30 chars, not table boilerplate, containing explicit requirement
     wording such as `shall`, `shall not`, `must`, `must not`, `is/are responsible for`, `is/are required to`),
     regardless of whether the passage has a number or names an already-modeled element.

Cross-references candidates against `requirement def`s in `MODEL.sysml` (detecting exact ID preservation and
ID drift when a model requirement cites a source ID under a different `<'ID'>`), filters out items already
decided in `gap_decisions.jsonl`, and ranks non-superseded work-item IDs first, then obligation passages,
then `id_drifted`, then superseded/draft items last.

    req_finder.py --survey WIKI [--id-pattern RE ...] [--json]
    req_finder.py MODEL.sysml WIKI [--log gap_decisions.jsonl] [--section TEXT] [--top 20] [--all] [--json]

Run the survey first: it says how much requirement material there is and where, and which ID shapes it uses.
Then model it page by page or section by section (`--section`), not a fixed number per round.
"""

from __future__ import annotations

import argparse
import json
import re
import signal
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import harvest  # noqa: E402
import wiki_kb  # noqa: E402

# Default ID shapes. A project with its own scheme passes `--id-pattern` or `req_id_patterns` in config.json
# (the survey, `--survey`, shows which shapes the material uses). A pattern's first group, if any, is the ID.
DEFAULT_ID_PATTERNS = (
    # SYS-REQ-001, NVWK-10054, LSP-REQ-317.01, FRS-13.2.2.3, SRD-0150a
    r"\b([A-Z]{2,8}(?:-[A-Z]{2,8})*-[A-Z]?\d{2,6}(?:\.\d{1,4})*[a-z]?)(?![\w-])",
    # [SRS015], [REQ12]: bracketed IDs without a dash
    r"\[([A-Z]{2,8}\d{2,6}[a-z]?)\]",
    # REQ-7, FR-1, NFR3: short IDs, only after a prefix that means requirement
    r"\b((?:REQ|FR|NFR|SR|SRS|UR|SYS|SWR|HWR|QR|PR|DR|IR|SEC|PER|USR)-?\d{1,2}[a-z]?)(?![\w.-])",
)
WORK_ITEM_ID = re.compile(DEFAULT_ID_PATTERNS[0])
SPEC_PREFIXES = frozenset({
    "ISO", "IEC", "IEEE", "SAE", "MIL", "RFC", "UTF", "SHA", "REV",
    "ANSI", "ASTM", "ASME", "DIN", "FIPS", "NIST", "ITU", "ETSI", "OMG",
    "ISBN", "ISSN", "DOI", "HTTP", "JSON", "UUID",
})

# What makes a passage a requirement candidate: wide on purpose. Documents bind with `shall`, `must`, `will`,
# `should`, `is to`, `needs to`, ... and each means what the document says (NPAC: `will` is informative; Pontis:
# `will` binds; a launch-vehicle spec: `will` is what others guarantee). A false candidate costs one read and a
# `harvest.py decide`; a missed one costs a hole in the model. Which strength an item has is decided per item
# (strength_hint, then the modeler), never per document. `May` before a number is the month (`May 27th`).
OBLIGATION_WORDS = (
    r"shall(?:\s+not)?|must(?:\s+not)?|will(?:\s+not)?|should(?:\s+not)?|may(?!\s+\d)(?:\s+not)?|"
    r"(?:is|are)\s+responsible\s+for|(?:(?:is|are)\s+)?required\s+to|needs?\s+to|ha(?:s|ve)\s+to|ought\s+to|"
    r"(?:is|are)\s+to\s+be\b|(?:is|are)\s+(?:prohibited|forbidden|not\s+(?:permitted|allowed))|"
    r"(?:as|is)\s+a\s+goal"
)
OBLIGATION_SENT = re.compile(rf"\b(?:{OBLIGATION_WORDS})\b", re.I)
OBLIGATION_PASSAGE = OBLIGATION_SENT

# strength_hint: the evidence, strongest first. The modeler decides; this is where to start.
TAG_STRENGTH = (
    (re.compile(r"^\W{0,2}\(M\)|\bmandatory\b|\bmust[- ]have\b|\bthreshold\b|"
                r"\b(?:priority|importance)\s*[:=]?\s*(?:high|essential|must|1|top|critical)\b", re.I), "required"),
    (re.compile(r"\bshould[- ]have\b|\bdesirable\b|\bobjective\b|\bas\s+a\s+goal\b|"
                r"\b(?:priority|importance)\s*[:=]?\s*(?:medium|should|2)\b", re.I), "goal"),
    (re.compile(r"^\W{0,2}\(O\)|\boptional\b|\bcould[- ]have\b|\bnice[- ]to[- ]have\b|"
                r"\b(?:priority|importance)\s*[:=]?\s*(?:low|could|3|optional)\b", re.I), "option"),
)
KEYWORDS = ("shall", "must", "will", "should", "may", "is")
DEF_SENTENCE = re.compile(
    r"[\"“'‘](?:shall|must|will|should|may|is)[,\"”'’]|RFC\s*2119|\b(?:shall|will|should|may)\s+(?:is|are)\s+used\s+to",
    re.I)
DEF_CLASS = (
    (re.compile(r"informative|not\s+(?:be\s+)?(?:required|mandatory|binding)|for\s+information", re.I), "info"),
    (re.compile(r"regardless|going\s+to\s+happen|outside\s+(?:the\s+)?control|by\s+others", re.I), "assumption"),
    (re.compile(r"may\s+or\s+may\s+not|optional|permitted|permissi", re.I), "option"),
    (re.compile(r"recommend|guidance|preference|preferred|desir|goal|suggest", re.I), "goal"),
    (re.compile(r"mandatory|binding|must\s+be\s+met|requirement|imperative|obligat|must\s+provide", re.I), "required"),
)
VERB_STRENGTH = (
    (re.compile(r"\bmay\s+not\b", re.I), "ambiguous", "verb `may not` (a ban, or only a possibility?)"),
    (re.compile(r"\b(?:shall|must|required|needs?\s+to|ha(?:s|ve)\s+to|(?:is|are)\s+to\s+be|responsible\s+for|"
                r"prohibited|forbidden|not\s+(?:permitted|allowed))\b", re.I), "required", None),
    (re.compile(r"\bwill\b", re.I), "required", "verb `will` (an assumption when its subject is not the system)"),
    (re.compile(r"\b(?:should|ought\s+to)\b", re.I), "goal", None),
    (re.compile(r"\bmay\b", re.I), "option", None),
)


def page_definitions(text: str) -> dict[str, str]:
    """What a page says its keywords mean: {"will": "info", ...}, from sentences that define them (`Use of the
    terms "is," "will," or "should" ... informative`). RFC 2119 gives its own map. Empty when the page says
    nothing, which is the usual case for a Polarion document assembled from work items."""
    out: dict[str, str] = {}
    flat = re.sub(r"\s+", " ", text)
    if re.search(r"RFC\s*2119", flat):
        out.update({"shall": "required", "must": "required", "should": "goal", "may": "option"})
    for sent in re.split(r"(?<=[.;])\s+", flat):
        if not DEF_SENTENCE.search(sent):
            continue
        words = [w.lower() for w in re.findall(r"[\"“'‘](shall|must|will|should|may|is)[,\"”'’]", sent, re.I)]
        words += [w.lower() for w in re.findall(r"\b(shall|will|should|may)\s+(?:is|are)\s+used\s+to", sent, re.I)]
        for rx, cls in DEF_CLASS:
            if rx.search(sent):
                for w in words:
                    out.setdefault(w, cls)
                break
    return out


def strength_hint(text: str, defs: dict[str, str] | None = None) -> tuple[str, str]:
    """(strength, evidence) for one candidate: a tag or priority field on the item first, then the page's own
    definition of the verb it uses, then the verb. `ambiguous` and `unknown` are for the modeler to decide."""
    for rx, strength in TAG_STRENGTH:
        m = rx.search(text)
        if m:
            return strength, f"tag `{m.group(0).strip()}`"
    for rx, strength, note in VERB_STRENGTH:
        m = rx.search(text)
        if not m:
            continue
        verb = re.sub(r"\s+", " ", m.group(0).lower())
        key = verb.split()[0] if verb.split()[0] in KEYWORDS else None
        if defs and key in defs:
            return defs[key], f"this page defines `{key}` as {defs[key]}"
        return strength, note or f"verb `{verb}`"
    return "unknown", "no tag and no modal verb: read the passage"


REQ_DEF_RE = re.compile(
    r"^\s*(?:abstract\s+)?requirement\s+def\s+(?:<['\"]?([^'\">]+)['\"]?>\s*)?(\w+)"
)
SRC_LINE_RE = re.compile(
    r"Source:\s*(.+?)\s*\(lines?\s*(\d+)(?:\s*[-\u2013]\s*(\d+))?\)(?:\s*:\s*\"([^\"]*)\")?"
)
STATUS_RE = re.compile(r"(?:^|\s)Status:\s*(?:Superseded|Obsolete|Archived)\b", re.I)


def compile_id_patterns(patterns=None) -> list[re.Pattern]:
    """The ID patterns to use: the project's own (strings or compiled), else the defaults."""
    return [p if isinstance(p, re.Pattern) else re.compile(p) for p in (patterns or DEFAULT_ID_PATTERNS)]


def _id_matches(text: str, pats: list[re.Pattern]):
    hits = []
    for p in pats:
        for m in p.finditer(text):
            hits.append((m.start(), m.group(1) if p.groups else m.group(0)))
    return [w for _, w in sorted(hits)]


def extract_work_ids(text: str, patterns=None) -> list[str]:
    """Return unique work-item IDs in order, excluding standard/spec prefixes."""
    seen: set[str] = set()
    out: list[str] = []
    for wid in _id_matches(text, compile_id_patterns(patterns)):
        prefix = re.split(r"[-\d]", wid, maxsplit=1)[0]
        if prefix in SPEC_PREFIXES or wid in seen:
            continue
        seen.add(wid)
        out.append(wid)
    return out


def count_obligations(text: str) -> int:
    """Count sentences containing explicit obligation wording."""
    sents = re.split(r"(?<=[.!?])\s+|\n+", text.strip())
    return sum(1 for s in sents if s and OBLIGATION_SENT.search(s))


def parse_requirements(model_text: str, patterns=None) -> list[dict]:
    """Extract every `requirement def` from SysML text: short_name, name, doc_text, sources, cited_ids."""
    masked, docs, strs = gr._mask(model_text)
    reqs: list[dict] = []
    cur: dict | None = None
    cur_depth = 0
    depth = 0

    def unescape_str(s: str) -> str:
        return s.replace('\\"', '"').replace("\\n", "\n")

    for raw in masked.splitlines():
        line = raw.strip()
        m = REQ_DEF_RE.match(line) if cur is None else None
        if m:
            cur = {
                "short_name": (m.group(1) or "").strip(),
                "name": m.group(2),
                "doc_parts": [],
                "subject": False,
            }
            cur_depth = depth
        elif cur is not None and re.match(r"subject\b", line):
            cur["subject"] = True
        if cur is not None:
            for d in re.findall(r"/\*#(\d+)\*/", line):
                cur["doc_parts"].append(docs[int(d)])
            for s in re.findall(r'"#(\d+)"', line):
                cur["doc_parts"].append(unescape_str(strs[int(s)]))
        depth += line.count("{") - line.count("}")
        if cur is not None and depth <= cur_depth:
            doc_text = "\n".join(cur.pop("doc_parts"))
            sources = [
                {
                    "path": sm.group(1).strip(),
                    "line": int(sm.group(2)),
                    "to": int(sm.group(3) or sm.group(2)),
                    "quote": sm.group(4) or "",
                }
                for sm in SRC_LINE_RE.finditer(doc_text)
            ]
            cited_ids = {wid.casefold() for wid in extract_work_ids(doc_text, patterns)}
            sm = STRENGTH_LINE.search(doc_text)
            reqs.append({
                "short_name": cur["short_name"],
                "name": cur["name"],
                "doc_text": doc_text,
                "sources": sources,
                "cited_ids": cited_ids,
                "subject": cur["subject"],
                "strength": sm.group(1) if sm else "required",
            })
            cur = None
    return reqs


SUPERSEDED_DIRS = frozenset({"archive", "archived", "superseded", "obsolete"})


STRENGTH_LINE = re.compile(r"^\s*Strength:\s*(required|goal|option|assumption|info)\b", re.M)
# `satisfy requirement : Pkg::Name;`, `satisfy Name by x;`, `satisfy r : Name`: the last segment of the path
SATISFY_RE = re.compile(r"\bsatisfy\s+(?:requirement\s+)?(?:\w+\s*:\s*|:\s*)?((?:\w+::)*\w+)")


def unconnected(model_text: str, reqs: list[dict] | None = None) -> list[dict]:
    """Requirements that touch nothing in the model: no part satisfies them and they name no subject. Each needs
    the part it is about, even if all the model knows of that part yet is an abstract stub (`#[sysml::part]` +
    `#[sysml::tbd]`), filled in when another section or document describes it. `info` statements are exempt."""
    reqs = parse_requirements(model_text) if reqs is None else reqs
    satisfied = {p.rsplit("::", 1)[-1] for p in SATISFY_RE.findall(gr._mask(model_text)[0])}
    return [r for r in reqs
            if r["strength"] != "info" and not r["subject"] and r["name"] not in satisfied]


_LIT = r'"((?:[^"\\]|\\.)*)"'
LOGIC_ATTR = re.compile(rf"#\[\s*sysml::(require_logic|logic_rule|logic_fact)\s*\((?:\s*id\s*=\s*{_LIT}\s*,)?\s*{_LIT}",
                        re.S)
PRED = re.compile(r"\b([a-z_]\w*)\s*\(")


def logic_summary(rust_src: str) -> dict:
    """The crate's logic statements and whether anything checks them. A `require_logic` statement is checked when
    one of its relations can reach a constraint (a rule concluding `false`) through the rules: only then can the
    compile-time check find a contradiction in it. A rule that only renames a relation (`a(X) => b(X)`) checks
    nothing by itself. `unchecked` lists the statements no constraint reaches; `relations` counts the distinct
    relations the statements use (many statements on few shared relations is what lets constraints meet them)."""
    stmts, rules, facts = [], [], 0
    for kind, _id, text in LOGIC_ATTR.findall(rust_src):
        if kind == "logic_fact":
            facts += 1
        elif kind == "logic_rule" or "=>" in text:
            rules.append(text)
        if kind == "require_logic":
            stmts.append(text)
    split = [(set(PRED.findall(r.split("=>")[0])), r.split("=>", 1)[1].strip()) for r in rules]
    # relations that feed a constraint, directly or through rules whose conclusion does
    reach = {p for body, head in split if head == "false" for p in body}
    grew = True
    while grew:
        grew = False
        for body, head in split:
            hp = PRED.findall(head)
            if hp and hp[0] in reach and not body <= reach:
                reach |= body
                grew = True
    unchecked = [t for t in stmts if "=>" not in t and not set(PRED.findall(t)) & reach]
    relations = {p for t in stmts for p in PRED.findall(t)}
    return {"statements": len(stmts), "rules": len(rules), "facts": facts, "relations": len(relations),
            "unchecked": unchecked}


ATOM = re.compile(r"\b([a-z_]\w*)\s*\(([^()]*)\)")
STRUCT_RE = re.compile(r"\bstruct\s+(\w+)")
REQ_ID_ATTR = re.compile(r"sysml::requirement\s*\(\s*id\s*=\s*\"([^\"]+)\"")


def _statements_by_requirement(rust_src: str) -> list[tuple[str, str]]:
    """(requirement id, statement) for every ground `require_logic` statement: the attributes in front of each
    struct belong to it."""
    out, start = [], 0
    for m in STRUCT_RE.finditer(rust_src):
        chunk = rust_src[start:m.end()]
        start = m.end()
        rid = REQ_ID_ATTR.search(chunk)
        for kind, _id, text in LOGIC_ATTR.findall(chunk):
            if kind == "require_logic" and "=>" not in text:
                out.append((rid.group(1) if rid else m.group(1), text))
    return out


def propose_constraints(rust_src: str, top: int = 15) -> dict:
    """Candidate constraints for the statements no constraint reaches, for the modeler to judge against the sources.

    `single_valued`: for a relation used by two or more statements, "one value per subject":
    `rel(X, A) && rel(X, B) && A != B => false` (the last argument depends on the others). Each candidate names the
    statements it would check and, when two of them already give one subject two values, the clash it would report:
    either a real contradiction in the sources or a sign that the candidate is false. `merge`: relations that look
    like one idea under several names (`provides`, `provides_api`), to rewrite on one relation so constraints can
    meet them. Nothing here is true until the modeler checks it against the passages."""
    lg = logic_summary(rust_src)
    unreached = set(lg["unchecked"])
    by_rel: dict[tuple[str, int], list[tuple[str, list[str], str]]] = {}
    for rid, text in _statements_by_requirement(rust_src):
        if text not in unreached:
            continue
        for pred, args in ATOM.findall(text):
            a = [x.strip() for x in args.split(",") if x.strip()]
            if len(a) >= 2 and all(x[:1].islower() or x[:1].isdigit() for x in a):
                by_rel.setdefault((pred, len(a)), []).append((rid, a, text))
    cands = []
    for (pred, n), uses in by_rel.items():
        if len(uses) < 2:
            continue
        keys: dict[tuple, dict[str, list[str]]] = {}
        for rid, a, _ in uses:
            keys.setdefault(tuple(a[:-1]), {}).setdefault(a[-1], []).append(rid)
        clashes = [{"subject": ", ".join(k), "values": {v: ids for v, ids in vals.items()}}
                   for k, vals in keys.items() if len(vals) > 1]
        vs = ", ".join(f"X{i + 1}" for i in range(n - 1))
        cands.append({
            "relation": pred,
            "rule": f"{pred}({vs}, A) && {pred}({vs}, B) && A != B => false",
            "checks": sorted({rid for rid, _, _ in uses}),
            "clashes": clashes,
        })
    cands.sort(key=lambda c: (-len(c["checks"]), c["relation"]))
    rels = sorted({p for t in lg["unchecked"] for p in PRED.findall(t)})
    groups: dict[str, list[str]] = {}
    for r in rels:
        groups.setdefault(r.split("_")[0], []).append(r)
    merge = [{"stem": k, "relations": v} for k, v in sorted(groups.items()) if len(v) > 1]
    return {"single_valued": cands[:top], "merge": merge[:top], "unreached": len(unreached)}


def _print_proposals(pr: dict) -> None:
    if not pr["unreached"]:
        return
    print("\nCandidate constraints (judge each against the passages; add only true ones, on the package module):")
    for c in pr["single_valued"]:
        print(f"  #[sysml::logic_rule(id = \"one_{c['relation']}\", \"{c['rule']}\")]  checks {len(c['checks'])}: "
              f"{', '.join(c['checks'][:6])}")
        for cl in c["clashes"]:
            print(f"      would clash on ({cl['subject']}): "
                  + "; ".join(f"{v} by {', '.join(ids)}" for v, ids in cl["values"].items())
                  + "  <- a contradiction in the sources, or the rule is false")
    if not pr["single_valued"]:
        print("  none: no relation is used by two unreached statements; rewrite them on shared relations")
    for g in pr["merge"]:
        print(f"  merge? {', '.join(g['relations'])}: one relation `{g['stem']}(Subject, What)` would let a constraint "
              "meet them")


# a number with a unit, read in a requirement's own source text: (pattern, rsysdsl unit, multiplier constant)
_UNITS = [
    (r"milli-?seconds?|msecs?|ms", "s", "MS"), (r"micro-?seconds?|usecs?|µs|μs", "s", "µ"),
    (r"seconds?|secs?", "s", ""), (r"minutes?|mins?", "s", "MIN"), (r"hours?|hrs?", "s", "HOUR"),
    (r"kHz", "Hz", "KHZ"), (r"MHz", "Hz", "MHZ"), (r"Hz", "Hz", ""),
]
QTY = re.compile(r"(\d[\d,]*(?:\.\d+)?)\s*(" + "|".join(u for u, _, _ in _UNITS) + r")\b")
_MAX = re.compile(r"(?:within|less than|under|no (?:more|later|longer) than|not (?:take |use |exceed )?(?:more|longer) "
                  r"than|not exceed|at most|up to|maximum(?: of)?|no greater than|a max(?:imum)? of)\s*(?:a |an )?$", re.I)
_MIN = re.compile(r"(?:at least|minimum(?: of)?|greater than|more than|no less than|not less than|exceed)\s*(?:a |an )?$",
                  re.I)
TBD_RE = re.compile(r"#\[\s*sysml::tbd\b")
RATIONALE_RE = re.compile(r'sysml::rationale\(\s*"Source: ([^"(]+?)\s*\(line (\d+)\):\s*((?:[^"\\]|\\.)*)"')


def _quantities(text: str) -> list[dict]:
    out = []
    for m in QTY.finditer(text):
        word = m.group(2)
        unit, mult = next((u, k) for pat, u, k in _UNITS if re.fullmatch(pat, word, re.I if u == "s" else 0))
        before = text[max(0, m.start() - 40):m.start()]
        mx, mn = _MAX.search(before), _MIN.search(before)
        cmp_ = "<=" if mx else ">=" if mn else "="
        start = m.start() - len((mx or mn).group(0)) if (mx or mn) else m.start()
        num = m.group(1).replace(",", "")
        val = num if "." in num else num + ".0"
        if mult == "µ":  # no constant in the DSL: the value in seconds, as a plain literal
            val, mult = f"{float(num) * 1e-6:.10f}".rstrip("0"), ""
        out.append({"value": float(num), "unit": unit, "default": f"{val} * {mult}" if mult else val,
                    "cmp": cmp_, "phrase": text[start:m.end()].strip()})
    return out


def numeric_tbds(rust_src: str) -> list[dict]:
    """Requirements still marked `#[sysml::tbd]` whose own source passage states a quantity with a unit (a time, a
    rate): the TBD is wrong, the bound is in the text. Each comes with the comparison its wording implies ("within",
    "at most": `<=`; "at least": `>=`; a bare value: `=`, to judge) and a ready struct in the limit / measured
    pattern, whose Source quote holds the value on its cited line."""
    out, start = [], 0
    for m in STRUCT_RE.finditer(rust_src):
        chunk = rust_src[start:m.end()]
        start = m.end()
        rid, rat = REQ_ID_ATTR.search(chunk), RATIONALE_RE.search(chunk)
        if not (rid and rat and TBD_RE.search(chunk)):
            continue
        qs = _quantities(rat.group(3))
        if not qs:
            continue
        q = next((x for x in qs if x["cmp"] != "="), qs[0])
        out.append({"id": rid.group(1), "struct": m.group(1), "path": rat.group(1).strip(), "line": int(rat.group(2)),
                    "quantities": qs, "bound": q, "text": rat.group(3)})
    return out


def numeric_snippet(it: dict, cmp_: str | None = None) -> str:
    q = it["bound"]
    note = "" if cmp_ or q["cmp"] != "=" else "    // a bare value in the text: choose the comparison it means\n"
    cmp_ = cmp_ or (q["cmp"] if q["cmp"] != "=" else "<=")
    name = "limit" if cmp_ == "<=" else "minimum"
    return (f"#[sysml::require_constraint(measured {cmp_} {name})]\n"
            f"pub struct {it['struct']} {{\n{note}"
            f"    /// Source: {it['path']} (line {it['line']}): \"{q['phrase']}\"\n"
            f"    #[sysml::attr(default = {q['default']}, unit = \"{q['unit']}\")]\n"
            f"    pub {name}: Quantity<f64>,\n"
            f"    /// EVIDENCE: the measured value (a test supplies it); no default.\n"
            f"    #[sysml::attr(unit = \"{q['unit']}\", evidence)]\n"
            f"    pub measured: Quantity<f64>,\n}}")


TBD_LINE = re.compile(r"^[ \t]*#\[\s*sysml::tbd\b[^\n]*\n", re.M)


def write_bounds(crate: Path, specs: list[str]) -> dict:
    """Write the bounds the modeler judged true, in one go. Each spec is a struct name from `numeric_tbds`
    (`Ftpp3_1_7`), with `:<=` or `:>=` to choose or override the comparison (a bare value needs one). The struct's
    `#[sysml::tbd]` becomes the `require_constraint` and its body the limit / measured attributes. Returns the
    written and the refused specs with the reason."""
    files = sorted(crate.glob("src/**/*.rs"))
    texts = {f: f.read_text(encoding="utf-8") for f in files}
    by_struct = {it["struct"]: it for it in numeric_tbds("\n".join(texts.values()))}
    written, refused = [], []
    for spec in specs:
        st, _, cmp_ = spec.partition(":")
        it = by_struct.get(st)
        if it is None:
            refused.append((spec, "not a TBD requirement whose passage states a bound"))
            continue
        if cmp_ and cmp_ not in ("<=", ">="):
            refused.append((spec, "the comparison is <= or >="))
            continue
        if not cmp_ and it["bound"]["cmp"] == "=":
            refused.append((spec, f"a bare value ({it['bound']['phrase']}): give the comparison, {st}:<= or {st}:>="))
            continue
        constraint, body = numeric_snippet(it, cmp_ or None).split("\n", 1)
        for f, text in texts.items():
            m = re.search(rf"(?m)^pub struct {re.escape(st)}\s*(?:\{{\s*\}}|;)", text)
            if not m:
                continue
            head_start = max(text.rfind("}\n", 0, m.start()), text.rfind(";\n", 0, m.start())) + 2
            head = TBD_LINE.sub(constraint + "\n", text[head_start:m.start()], count=1)
            texts[f] = text[:head_start] + head + body + text[m.end():]
            f.write_text(texts[f], encoding="utf-8")
            written.append(spec)
            break
        else:
            refused.append((spec, "struct not found as `pub struct Name {}`"))
    return {"written": written, "refused": refused}


def _print_numeric(items: list[dict], top: int) -> None:
    if not items:
        return
    print(f"\nRequirements marked TBD whose own passage states a bound ({len(items)}): drop the #[sysml::tbd] and "
          "write the bound. Check each against its sentence (a precondition is not a bound), then write the true ones "
          "at once: req_finder.py <model> <wiki> --crate <crate> --write-bounds Struct1 'Struct2:>=' ...")
    for it in items[:top]:
        qs = "; ".join(f"{q['phrase']} [{q['cmp']}]" for q in it["quantities"])
        print(f"  {it['id']} ({it['struct']}, line {it['line']}): {qs}")
    if items:
        print("  for example:\n" + "\n".join("    " + ln for ln in numeric_snippet(items[0]).splitlines()))


def crate_source(crate: Path) -> str:
    return "\n".join(f.read_text(encoding="utf-8", errors="replace") for f in sorted(crate.glob("src/**/*.rs")))


def _is_superseded(sec: dict) -> bool:
    """Only explicit markers: the section's revision flag, a `Status: Superseded|Obsolete|Archived` line, or a
    folder named exactly archive/archived/superseded/obsolete. A word inside a page name (`Draft_Interfaces.md`,
    `ArchiveManager.md`) is not one, and a draft is still the material."""
    if sec.get("revision"):
        return True
    if any(part.casefold() in SUPERSEDED_DIRS for part in Path(sec["path"]).parts[:-1]):
        return True
    return bool(STATUS_RE.search(sec.get("text", "")))


def _short_name_matches(short_name: str, wid: str) -> bool:
    sn = short_name.casefold()
    wc = wid.casefold()
    if not sn:
        return False
    if sn == wc:
        return True
    return sn.startswith(wc) and len(sn) > len(wc) and not sn[len(wc)].isdigit()


def _source_matches_passage(sources: list[dict], paths: set[str], line: int, line_end: int,
                            cand_norm: str = "") -> bool:
    norm_paths = {p.casefold() for p in paths}
    for src in sources:
        if src["path"].casefold() not in norm_paths:
            continue
        q_norm = gr.norm(src.get("quote", ""))
        exact = src["line"] <= line_end and src["to"] >= line
        if exact:
            if not q_norm or not cand_norm or q_norm in cand_norm or cand_norm in q_norm:
                return True
            q_words = set(q_norm.split())
            if q_words and len(q_words & set(cand_norm.split())) * 2 >= len(q_words):
                return True
        elif src["line"] - 2 <= line_end and src["to"] + 2 >= line:
            if q_norm and cand_norm:
                if q_norm in cand_norm or cand_norm in q_norm:
                    return True
                q_words = set(q_norm.split())
                if q_words and len(q_words & set(cand_norm.split())) * 2 >= len(q_words):
                    return True
            elif src["line"] - 1 <= line_end and src["to"] + 1 >= line:
                return True
    return False


def _req_label(req: dict) -> str:
    return f"<'{req['short_name']}'> {req['name']}" if req["short_name"] else req["name"]


def _collect_candidates(c: gr.Corpus, patterns=None) -> list[dict]:
    """Scan wiki corpus for work-item IDs (grouped by (id, canon_path)) and unnumbered obligation passages."""
    copy_group = gr.copy_group(c)
    work_groups: dict[tuple[str, str], dict] = {}
    unnumbered: list[dict] = []
    seen_unnumbered: set[tuple[str, int]] = set()

    for sec in c.sections:
        canon = copy_group.get(sec["path"], sec["path"])
        all_paths = {sec["path"], *sec.get("same_as", [])}
        superseded = _is_superseded(sec)
        heading_prose = gr.prose(sec["heading"])
        heading_ids = extract_work_ids(heading_prose, patterns)

        for ps in sec["passages"]:
            raw = ps["text"]
            text = gr.prose(raw)
            ps_ids = extract_work_ids(text, patterns)
            oblig = count_obligations(text)
            has_num = bool(gr.QUANTITY.search(text))
            cited = bool(ps["cited"] or sec["cited_page"])
            ps_lines = max(1, raw.count("\n") + 1)
            line_end = ps["line"] + ps_lines - 1

            target_ids = ps_ids or heading_ids
            if target_ids:
                for wid in target_ids:
                    if oblig == 0 and text.count("|") > 8 and "-REQ-" not in wid:
                        continue  # wide BOM/inventory table row with no obligation wording
                    gk = (wid, canon)
                    grp = work_groups.get(gk)
                    if grp is None:
                        work_groups[gk] = {
                            "id": wid,
                            "key": wid,
                            "kind": "work_item",
                            "path": sec["path"],
                            "all_paths": set(all_paths),
                            "line": ps["line"],
                            "line_end": line_end,
                            "heading": sec["heading"],
                            "obligations": oblig,
                            "has_number": has_num,
                            "superseded": superseded,
                            "cited": cited,
                            "texts": [text] if text else [],
                        }
                    else:
                        grp["all_paths"].update(all_paths)
                        if sec["path"] == canon and grp["path"] != canon:
                            grp["path"] = sec["path"]
                            grp["line"] = ps["line"]
                            grp["line_end"] = line_end
                            grp["heading"] = sec["heading"]
                        if sec["path"] == grp["path"]:
                            grp["obligations"] += oblig
                            grp["line_end"] = max(grp["line_end"], line_end)
                            if text and text not in grp["texts"]:
                                grp["texts"].append(text)
                        grp["has_number"] = grp["has_number"] or has_num
                        grp["superseded"] = grp["superseded"] and superseded
                        grp["cited"] = grp["cited"] or cited
            else:
                if sec["path"] != canon:
                    continue
                if len(text) < 30 or text.count("|") > 3 or '"header"' in raw:
                    continue
                if not OBLIGATION_PASSAGE.search(text) or DEF_SENTENCE.search(text):
                    continue  # no obligation wording, or the page defining its keywords
                uk = (canon, ps["line"])
                if uk in seen_unnumbered:
                    continue
                seen_unnumbered.add(uk)
                key = f"{sec['path']}:{ps['line']}"
                unnumbered.append({
                    "id": None,
                    "key": key,
                    "kind": "obligation",
                    "path": sec["path"],
                    "all_paths": set(all_paths),
                    "line": ps["line"],
                    "line_end": line_end,
                    "heading": sec["heading"],
                    "obligations": max(1, oblig),
                    "has_number": has_num,
                    "superseded": superseded,
                    "cited": cited,
                    "texts": [text],
                })

    candidates = list(work_groups.values()) + unnumbered
    page_text: dict[str, list[str]] = {}
    for sec in c.sections:
        page_text.setdefault(sec["path"], []).append(sec.get("text", ""))
    defs = {path: page_definitions("\n".join(t)) for path, t in page_text.items()}
    for cand in candidates:
        full = " ".join(cand["texts"])
        cand["strength"], cand["strength_evidence"] = strength_hint(full, defs.get(cand["path"]))
        cand["text"] = " ".join(cand.pop("texts"))[:400]
        cand["item_id"] = harvest.item_id(cand["path"], cand["line"], cand["key"])
    return candidates


def _in_section(cand: dict, section: str | None) -> bool:
    if not section:
        return True
    s = section.casefold()
    return s in cand["path"].casefold() or s in gr.prose(cand["heading"]).casefold()


STRENGTH_WEIGHT = {"required": 1.0, "goal": 0.8, "ambiguous": 0.8, "unknown": 0.7, "option": 0.6,
                   "assumption": 0.6, "info": 0.4}


def find(model_path: Path, wiki_dir: Path, log_path: Path | None = None,
         top: int | None = 20, include_all: bool = False, patterns=None, section: str | None = None) -> dict:
    model_text = model_path.read_text(encoding="utf-8")
    model = gr.parse_model(model_text)
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), model, set())
    pats = compile_id_patterns(patterns)
    reqs = parse_requirements(model_text, pats)
    decided = harvest.read_log(log_path)
    candidates = [x for x in _collect_candidates(c, pats) if _in_section(x, section)]

    evaluated: list[dict] = []
    id_drifted_items: list[dict] = []
    n_modeled = 0
    n_modeled_orig = 0
    n_drifted = 0
    n_decided = 0
    n_open = 0
    n_open_work = 0

    for cand in candidates:
        wid = cand["id"]
        all_paths = cand.pop("all_paths")
        line_end = cand.pop("line_end")
        modeled_by: list[str] = []
        drifted_to: list[str] = []

        if wid is not None:
            modeled_by = [_req_label(r) for r in reqs if _short_name_matches(r["short_name"], wid)]
            if not modeled_by:
                w_cf = wid.casefold()
                drifted_to = [_req_label(r) for r in reqs if w_cf in r["cited_ids"]]
        else:
            cand_norm = gr.norm(cand["text"])
            modeled_by = [
                _req_label(r) for r in reqs
                if _source_matches_passage(r["sources"], all_paths, cand["line"], line_end, cand_norm)
            ]

        dec_rec = decided.get(cand["item_id"])
        if dec_rec is None and wid is not None:
            dec_rec = decided.get("req:" + gr.norm(wid))
        if dec_rec is None:
            dec_rec = decided.get("req:" + gr.norm(cand["key"]))
        if dec_rec is None:  # logged by page and line, under the modeler's own --item text
            dec_rec = next((decided[k] for p in all_paths for ln in range(cand["line"], max(line_end, cand["line"]) + 1)
                            if (k := harvest.req_at(p, ln)) in decided), None)

        modeled_exact = bool(modeled_by)
        id_drifted = bool(drifted_to) and not modeled_exact
        decision_name = None

        if modeled_exact:
            status = "modeled"
            n_modeled += 1
            if wid is not None:
                n_modeled_orig += 1
        elif dec_rec is not None:
            status = "decided"
            decision_name = dec_rec.get("decision")
            n_decided += 1
        elif id_drifted:
            status = "id_drifted"
            n_drifted += 1
            n_open += 1
            if wid is not None:
                n_open_work += 1
        else:
            status = "open"
            n_open += 1
            if wid is not None:
                n_open_work += 1

        if cand["superseded"]:
            tier = 3
        elif id_drifted:
            tier = 2
        elif wid is not None:
            tier = 0
        else:
            tier = 1

        score = (1.0 + cand["obligations"]) * (1.5 if cand["cited"] else 1.0) + (0.25 if cand["has_number"] else 0.0)
        score *= STRENGTH_WEIGHT.get(cand["strength"], 1.0)
        if cand["superseded"]:
            score /= 4.0

        item = {
            **cand,
            "status": status,
            "modeled_original_id": bool(modeled_exact and wid is not None),
            "id_drifted": id_drifted,
            "drifted_to": drifted_to,
            "modeled_by": modeled_by,
            "decision": decision_name,
            "score": round(score, 2),
            "_tier": tier,
        }
        if id_drifted and status == "id_drifted":
            id_drifted_items.append({k: v for k, v in item.items() if k != "_tier"})
        if include_all or status in ("open", "id_drifted"):
            evaluated.append(item)

    evaluated.sort(key=lambda x: (x["_tier"], -x["score"], x["path"], x["line"]))
    for x in evaluated:
        x.pop("_tier", None)

    items = evaluated[:top] if top else evaluated
    loose = [_req_label(r) for r in unconnected(model_text, reqs)]
    return {
        "unconnected": loose,
        "summary": {
            "unconnected": len(loose),
            "total_candidates": len(candidates),
            "modeled": n_modeled,
            "modeled_original_id": n_modeled_orig,
            "id_drifted": n_drifted,
            "decided": n_decided,
            "open": n_open,
            "open_work_items": n_open_work,
        },
        "id_drifted_items": id_drifted_items,
        "items": items,
    }


LEADING_TOKEN = re.compile(r"^\W{0,3}([^\s:]*\d[^\s:]*)")


def survey(wiki_dir: Path, patterns=None) -> dict:
    """What the material holds before anyone models it: requirement candidates by page and kind, the ID prefixes
    the ID patterns found, and the leading tokens of obligation passages with no ID (numbered clauses such as
    `5.2.3.3` or IDs in a shape the patterns miss: give those with --id-pattern). Plan the requirements pass from
    this, one page or section at a time, rather than a fixed number per round."""
    pats = compile_id_patterns(patterns)
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), gr.parse_model("package P {\n}\n"), set())
    cands = _collect_candidates(c, pats)
    pages: dict[str, dict] = {}
    prefixes: dict[str, dict] = {}
    leading: dict[str, int] = {}
    words = {"shall": 0, "must": 0, "will": 0, "should": 0, "may": 0, "responsible for": 0, "required to": 0}
    strengths: dict[str, int] = {}
    for cand in cands:
        pg = pages.setdefault(cand["path"], {"page": cand["path"], "with_id": 0, "obligation_only": 0,
                                              "superseded": 0, "sections": set()})
        pg["sections"].add(gr.prose(cand["heading"]))
        pg["superseded"] += cand["superseded"]
        strengths[cand["strength"]] = strengths.get(cand["strength"], 0) + 1
        low = cand["text"].casefold()
        for w in words:
            words[w] += len(re.findall(rf"\b{w}\b", low))
        if cand["id"]:
            pg["with_id"] += 1
            pre = re.split(r"[-\d]", cand["id"], maxsplit=1)[0]
            px = prefixes.setdefault(pre, {"prefix": pre, "count": 0, "examples": []})
            px["count"] += 1
            if len(px["examples"]) < 3:
                px["examples"].append(cand["id"])
        else:
            pg["obligation_only"] += 1
            m = LEADING_TOKEN.match(cand["text"])
            if m:
                tok = re.sub(r"\d", "9", m.group(1))
                leading[tok] = leading.get(tok, 0) + 1
    # what else the requirement pages hold: definitions, design, decisions, tables. Model it too: it is the
    # structure the requirements attach to.
    cand_lines = {(x["path"], x["line"]) for x in cands}
    page_text: dict[str, list[str]] = {}
    for sec in c.sections:
        page_text.setdefault(sec["path"], []).append(sec.get("text", ""))
        if sec["path"] not in pages:
            continue
        pages[sec["path"]]["design"] = pages[sec["path"]].get("design", 0) + sum(
            1 for ps in sec["passages"] if (sec["path"], ps["line"]) not in cand_lines and len(ps["text"]) >= 30)
    for pg in pages.values():
        pg["sections"] = len(pg["sections"])
        pg.setdefault("design", 0)
        pg["definitions"] = page_definitions("\n".join(page_text.get(pg["page"], [])))
    return {
        "strength_hints": dict(sorted(strengths.items(), key=lambda kv: -kv[1])),
        "total": len(cands),
        "with_id": sum(1 for x in cands if x["id"]),
        "obligation_only": sum(1 for x in cands if not x["id"]),
        "superseded": sum(1 for x in cands if x["superseded"]),
        "obligation_words": words,
        "id_prefixes": sorted(prefixes.values(), key=lambda x: -x["count"]),
        "leading_tokens": sorted(({"shape": k, "count": v} for k, v in leading.items()), key=lambda x: -x["count"]),
        "pages": sorted(pages.values(), key=lambda x: x["page"]),
    }


def _print_survey(sv: dict) -> None:
    print(f"Requirement candidates: {sv['total']} ({sv['with_id']} with an ID, {sv['obligation_only']} obligation "
          f"passages without one, {sv['superseded']} marked superseded)")
    print("Obligation words: " + ", ".join(f"{k} {v}" for k, v in sv["obligation_words"].items()))
    print("Strength hints (the modeler decides each): " + ", ".join(f"{k} {v}" for k, v in sv["strength_hints"].items()))
    for pg in sv["pages"]:
        if pg["definitions"]:
            print(f"  {pg['page']} defines its keywords: "
                  + ", ".join(f"{k} = {v}" for k, v in pg["definitions"].items()))
    if sv["id_prefixes"]:
        print("ID prefixes: " + "; ".join(f"{p['prefix']} {p['count']} (e.g. {', '.join(p['examples'])})"
                                         for p in sv["id_prefixes"][:15]))
    shapes = [t for t in sv["leading_tokens"] if t["count"] > 1]
    if shapes:
        print("Passages without an ID start with (an ID shape the patterns miss? pass --id-pattern): "
              + "; ".join(f"`{t['shape']}` {t['count']}" for t in shapes[:10]))
    print("\nBy page (with ID / obligation only / superseded / sections / other passages: definitions, design, "
          "decisions, tables, to model as structure):")
    for pg in sv["pages"]:
        print(f"  {pg['page']}: {pg['with_id']} / {pg['obligation_only']} / {pg['superseded']} / {pg['sections']}"
              f" / {pg['design']}")


def config_patterns(config: Path | None) -> list[str] | None:
    """`req_id_patterns` from a project's config.json, if it has any."""
    if config and config.is_file():
        return json.loads(config.read_text(encoding="utf-8")).get("req_id_patterns") or None
    return None


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path, help="the emitted model (with --survey: the wiki)")
    ap.add_argument("wiki", type=Path, nargs="?")
    ap.add_argument("--survey", action="store_true",
                    help="count the candidates by page, ID prefix and obligation word, before modeling any")
    ap.add_argument("--id-pattern", action="append", default=[],
                    help="a regex for this project's requirement IDs (repeatable; first group = the ID); "
                         "replaces the defaults")
    ap.add_argument("--config", type=Path, help="the project's config.json (its `req_id_patterns`)")
    ap.add_argument("--section", help="only candidates whose page path or heading contains this text")
    ap.add_argument("--crate", type=Path, help="the model's crate: also list logic statements no rule relates")
    ap.add_argument("--write-bounds", nargs="+", metavar="STRUCT[:<=|:>=]",
                    help="with --crate: write these listed bounds (the ones you judged true) into the crate")
    ap.add_argument("--log", type=Path, help="outcome log (gap_decisions.jsonl) of decided items")
    ap.add_argument("--top", type=int, default=20)
    ap.add_argument("--all", dest="include_all", action="store_true", help="include modeled and decided items too")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    pats = a.id_pattern or config_patterns(a.config)
    if a.survey:
        sv = survey(a.wiki or a.model, pats)
        if a.json:
            print(json.dumps(sv, indent=1))
        else:
            _print_survey(sv)
        return
    if a.write_bounds:
        if not a.crate:
            ap.error("--write-bounds needs --crate")
        res = write_bounds(a.crate, a.write_bounds)
        print(f"wrote {len(res['written'])} bounds: {', '.join(res['written'])}")
        for spec, why in res["refused"]:
            print(f"  refused {spec}: {why}")
        return
    if a.wiki is None:
        ap.error("give MODEL and WIKI (or --survey WIKI)")
    res = find(a.model, a.wiki, log_path=a.log, top=a.top, include_all=a.include_all, patterns=pats,
               section=a.section)
    if a.json:
        print(json.dumps(res, indent=1))
        return
    s = res["summary"]
    print(
        f"Requirements: {s['total_candidates']} total | {s['modeled']} modeled "
        f"({s['modeled_original_id']} original ID) | {s['id_drifted']} id_drifted | "
        f"{s['decided']} decided | {s['open']} open ({s['open_work_items']} work-item IDs) | "
        f"{s['unconnected']} modeled but touching no part"
    )
    if a.crate:
        lg_ = logic_summary(crate_source(a.crate))
        print(f"Logic: {lg_['statements']} require_logic statements on {lg_['relations']} distinct relations, "
              f"{lg_['rules']} rules, {lg_['facts']} facts; {len(lg_['unchecked'])} statements no constraint "
              "(a rule concluding `false`) reaches, so nothing can contradict them:")
        for t in lg_["unchecked"][:15]:
            print(f"  {t}")
        _print_proposals(propose_constraints(crate_source(a.crate)))
        _print_numeric(numeric_tbds(crate_source(a.crate)), a.top)
    if res["unconnected"]:
        print("\nRequirements that touch no part of the model (give each the part it is about: an abstract "
              "#[sysml::part] stub with #[sysml::tbd] when nothing more is known yet, then satisfy it):")
        for r in res["unconnected"]:
            print(f"  {r}")
    if res["id_drifted_items"]:
        print("\nID-drifted (rename model requirement ID to match source):")
        for d in res["id_drifted_items"]:
            print(f"  [{d['item_id']}] {d['id']} -> {', '.join(d['drifted_to'])}  {d['path']} (line {d['line']})")
    if res["items"]:
        label = "All items" if a.include_all else "Open items"
        print(f"\n{label} (showing {len(res['items'])}):")
        for it in res["items"]:
            tags = [f"{it['strength']}: {it['strength_evidence']}", f"{it['obligations']} oblig"]
            if it["has_number"]:
                tags.append("qty")
            if it["superseded"]:
                tags.append("superseded")
            if it["cited"]:
                tags.append("cited")
            if it["status"] != "open":
                tags.append(it["status"])
            print(
                f"  [{it['item_id']}] {it['key']}  ({', '.join(tags)}) {it['path']} (line {it['line']}) "
                f"§ {it['heading']}\n      \"{it['text'][:240]}\""
            )


if __name__ == "__main__":
    main()
