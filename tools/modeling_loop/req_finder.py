#!/usr/bin/env python3
"""What requirements the sources state that the model does not have yet.

Scans every wiki section and passage (via wiki_kb.Wiki + gap_report.Corpus) for two kinds of requirement
candidates:
  1. Work-item / Polarion / Spec IDs (e.g. `SYS-REQ-001`, `NVWK-10054`), filtering out standard/spec/date
     prefixes (`ISO-`, `IEC-`, `IEEE-`, `SAE-`, `MIL-`, `RFC-`, `UTF-`, `SHA-`, `REV-`), grouped by `(id, path)`.
  2. Unnumbered obligation passages (at least 30 chars, not table boilerplate, containing explicit requirement
     wording such as `shall`, `shall not`, `must`, `must not`, `is/are responsible for`, `is/are required to`),
     regardless of whether the passage has a number or names an already-modeled element.

Cross-references candidates against `requirement def`s in `MODEL.sysml` (detecting exact ID preservation and
ID drift when a model requirement cites a source ID under a different `<'ID'>`), filters out items already
decided in `gap_decisions.jsonl`, and ranks non-superseded work-item IDs first, then obligation passages,
then `id_drifted`, then superseded/draft items last.

    req_finder.py MODEL.sysml WIKI [--log gap_decisions.jsonl] [--top 20] [--all] [--json]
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

WORK_ITEM_ID = re.compile(r"\b([A-Z]{2,8}-(?:REQ-)?[A-Z]?\d{2,6})\b")
SPEC_PREFIXES = frozenset({
    "ISO", "IEC", "IEEE", "SAE", "MIL", "RFC", "UTF", "SHA", "REV",
    "ANSI", "ASTM", "ASME", "DIN", "FIPS", "NIST", "ITU", "ETSI", "OMG",
    "ISBN", "ISSN", "DOI", "HTTP", "JSON", "UUID",
})

OBLIGATION_SENT = re.compile(
    r"\b(?:shall(?:\s+not)?|must(?:\s+not)?|(?:is|are)\s+responsible\s+for|(?:(?:is|are)\s+)?required\s+to)\b",
    re.I,
)
OBLIGATION_PASSAGE = re.compile(
    r"\b(?:shall(?:\s+not)?|must(?:\s+not)?|(?:is|are)\s+responsible\s+for|(?:is|are)\s+required\s+to)\b",
    re.I,
)

REQ_DEF_RE = re.compile(
    r"^\s*(?:abstract\s+)?requirement\s+def\s+(?:<['\"]?([^'\">]+)['\"]?>\s*)?(\w+)"
)
SRC_LINE_RE = re.compile(
    r"Source:\s*(.+?)\s*\(lines?\s*(\d+)(?:\s*[-\u2013]\s*(\d+))?\)(?:\s*:\s*\"([^\"]*)\")?"
)
STATUS_RE = re.compile(r"(?:^|\s)Status:\s*(?:Superseded|Draft|Obsolete|Archived)\b", re.I)


def extract_work_ids(text: str) -> list[str]:
    """Return unique work-item IDs in order, excluding standard/spec prefixes."""
    seen: set[str] = set()
    out: list[str] = []
    for wid in WORK_ITEM_ID.findall(text):
        prefix = wid.split("-", 1)[0]
        if prefix in SPEC_PREFIXES or wid in seen:
            continue
        seen.add(wid)
        out.append(wid)
    return out


def count_obligations(text: str) -> int:
    """Count sentences containing explicit obligation wording."""
    sents = re.split(r"(?<=[.!?])\s+|\n+", text.strip())
    return sum(1 for s in sents if s and OBLIGATION_SENT.search(s))


def parse_requirements(model_text: str) -> list[dict]:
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
            }
            cur_depth = depth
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
            cited_ids = {wid.casefold() for wid in extract_work_ids(doc_text)}
            reqs.append({
                "short_name": cur["short_name"],
                "name": cur["name"],
                "doc_text": doc_text,
                "sources": sources,
                "cited_ids": cited_ids,
            })
            cur = None
    return reqs


def _is_superseded(sec: dict) -> bool:
    if sec.get("revision"):
        return True
    low = sec["path"].lower()
    if "archive" in low or "draft" in low or "superseded" in low or "obsolete" in low:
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


def _collect_candidates(c: gr.Corpus) -> list[dict]:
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
        heading_ids = extract_work_ids(heading_prose)

        for ps in sec["passages"]:
            raw = ps["text"]
            text = gr.prose(raw)
            ps_ids = extract_work_ids(text)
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
                if not OBLIGATION_PASSAGE.search(text):
                    continue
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
    for cand in candidates:
        cand["text"] = " ".join(cand.pop("texts"))[:400]
        cand["item_id"] = harvest.item_id(cand["path"], cand["line"], cand["key"])
    return candidates


def find(model_path: Path, wiki_dir: Path, log_path: Path | None = None,
         top: int | None = 20, include_all: bool = False) -> dict:
    model_text = model_path.read_text(encoding="utf-8")
    model = gr.parse_model(model_text)
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), model, set())
    reqs = parse_requirements(model_text)
    decided = harvest.read_log(log_path)
    candidates = _collect_candidates(c)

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
    return {
        "summary": {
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


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--log", type=Path, help="outcome log (gap_decisions.jsonl) of decided items")
    ap.add_argument("--top", type=int, default=20)
    ap.add_argument("--all", dest="include_all", action="store_true", help="include modeled and decided items too")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    res = find(a.model, a.wiki, log_path=a.log, top=a.top, include_all=a.include_all)
    if a.json:
        print(json.dumps(res, indent=1))
        return
    s = res["summary"]
    print(
        f"Requirements: {s['total_candidates']} total | {s['modeled']} modeled "
        f"({s['modeled_original_id']} original ID) | {s['id_drifted']} id_drifted | "
        f"{s['decided']} decided | {s['open']} open ({s['open_work_items']} work-item IDs)"
    )
    if res["id_drifted_items"]:
        print("\nID-drifted (rename model requirement ID to match source):")
        for d in res["id_drifted_items"]:
            print(f"  [{d['item_id']}] {d['id']} -> {', '.join(d['drifted_to'])}  {d['path']} (line {d['line']})")
    if res["items"]:
        label = "All items" if a.include_all else "Open items"
        print(f"\n{label} (showing {len(res['items'])}):")
        for it in res["items"]:
            tags = [f"{it['obligations']} oblig"]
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
