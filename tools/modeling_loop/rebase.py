"""Rebase a model's Source line numbers onto a re-exported wiki.

A `Source: Page.md (line N): "quote"` cites a line. When the wiki is exported again (a document changed, a page
was added and `Related:` lines moved), lines shift: the truth check then reports `quote_moved` and the ratchet
rejects the next round for misplaced quotes, though nothing the model states changed. This rewrites N for every
quote still found on its page (the occurrence nearest the old line), and lists the quotes no longer on their page:
the facts whose source changed, for the next round to check (with --proj they become open disputes).

    rebase.py CRATE WIKI [--write] [--proj PROJ --round N]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import truth as tr  # noqa: E402

SOURCE = re.compile(r'(Source:\s*(?P<path>[^\n("]+?\.md)\s*\(line )(?P<line>\d+)(\):\s*\\?")(?P<quote>.*?)(?=\\?")')


def _lines_of(wiki: Path, path: str) -> list[str]:
    f = wiki / path
    return f.read_text(encoding="utf-8").splitlines() if f.is_file() else []


def locate(wiki: Path, path: str, line: int, quote: str) -> int | None:
    """The line of the page that holds the quote, nearest the cited one; None when the page no longer has it."""
    q = tr._canon(quote.replace('\\"', '"'))
    hits = [k for k, ln in enumerate(_lines_of(wiki, path), 1) if q and q in tr._canon(ln)]
    return min(hits, key=lambda k: abs(k - line)) if hits else None


def rebase(crate: Path, wiki: Path, write: bool = False) -> dict:
    moved, gone = 0, []
    for f in sorted((crate / "src").rglob("*.rs")):
        text = f.read_text(encoding="utf-8")

        def fix(m: re.Match) -> str:
            nonlocal moved
            old = int(m.group("line"))
            new = locate(wiki, m.group("path").strip(), old, m.group("quote"))
            if new is None:
                gone.append({"file": str(f), "path": m.group("path").strip(), "line": old, "quote": m.group("quote")})
                return m.group(0)
            if new != old:
                moved += 1
            return f"{m.group(1)}{new}{m.group(4)}{m.group('quote')}"
        out = SOURCE.sub(fix, text)
        if write and out != text:
            f.write_text(out, encoding="utf-8")
    return {"moved": moved, "gone": gone}


def open_disputes(proj: Path, gone: list[dict], rnd: int) -> int:
    """A quote no longer on its page: the facts citing it (values, parts, ports) become open disputes
    (`source_changed`)."""
    import ledger as lg
    import model_index as mi
    model = proj / "rounds" / f"r{rnd:02d}" / "model.sysml"
    if not gone or not model.exists():
        return 0
    lost = {(g["path"], g["quote"]) for g in gone}
    rows = []
    import judge
    idx = mi.load(model)
    els = idx["elements"]
    for fct in lg.facts(idx):
        for s in fct.get("sources", []):
            if (s["path"], s["quote"]) in lost:
                rows.append({"key": fct["key"], "id": fct["id"], "statement": judge.statement(fct, els),
                             "verdict": "source_changed", "sources": [{"path": s["path"], "line": s["line"]}],
                             "note": "the quote is no longer on its page after a re-export", "round": rnd,
                             "status": "open"})
                break
    with (proj / "disputes.jsonl").open("a", encoding="utf-8") as fh:
        fh.writelines(json.dumps(r) + "\n" for r in rows)
    return len(rows)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("crate", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--write", action="store_true", help="rewrite the line numbers (default: report only)")
    ap.add_argument("--proj", type=Path, help="open disputes in PROJ for the facts whose quote is gone")
    ap.add_argument("--round", type=int, help="the last accepted round (its model names the facts)")
    a = ap.parse_args()
    res = rebase(a.crate, a.wiki, a.write)
    print(f"{res['moved']} Source line numbers {'moved' if a.write else 'to move (--write)'}; "
          f"{len(res['gone'])} quotes no longer on their page")
    for g in res["gone"]:
        print(f"  gone: {g['path']} (line {g['line']}): \"{g['quote'][:90]}\"")
    if a.proj and a.round is not None:
        print(f"{open_disputes(a.proj, res['gone'], a.round)} open disputes added")


if __name__ == "__main__":
    main()
