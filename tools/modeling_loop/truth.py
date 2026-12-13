"""The truth check: is each sourced value of a model stated on the line it cites?

For every value fact (ledger.py `has_value`) with a `Source: page.md (line N): "quote"`:

  verified            the quote is on line N of the page, and the value's number is in the quote (as written, or
                      after a common unit conversion: lb/kg, ft/m, mi/km, lbf/N, h/s, ...; within 0.5 %)
  verified_text       a text value (a name, an enum literal) whose words are in the quote
  quote_near_line     the quote is not on line N but within 3 lines of it
  quote_moved         the quote is elsewhere on the cited page (the page changed): fix the line number
  quote_not_on_line   the quote is not on the cited page, or the page does not exist
  derived_count       an integer that counts what the quote lists ("12, 13 and 14" -> 3): an inference, kept apart
  flag_quoted         a true/false flag whose quote is on its line (the line is all a flag can cite)
  value_not_in_quote  the quote is there, the value is not
  no_source           a value with no source

It also checks every other `Source:` quote of the model (parts, features, behaviour): is it on its cited line.
It checks that the sources *state* the value; not that the value belongs to this element (that is the judge's
question, judge.py). Domain-free.

    truth.py MODEL.sysml WIKI [--json] [--show bad]
"""

from __future__ import annotations

import argparse
import json
import re
import signal
import sys
from functools import lru_cache
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import ledger as lg  # noqa: E402
import model_index as mi  # noqa: E402

# one factor per common conversion; both directions are tried
FACTORS = [0.45359237, 0.3048, 0.0254, 1.609344, 1609.344, 1.852, 1852.0, 4.4482216, 4448.2216, 1000.0,
           3600.0, 60.0, 86400.0, 24.0, 1440.0, 0.0174532925, 0.44704, 0.01, 1e6, 1e9, 1e-3, 907.18474, 1016.0469,
           0.9144, 28.316846592, 3.785411784, 0.000145037738, 6894.757, 101325.0, 1.3558179483]
SCALE = {"thousand": 1e3, "million": 1e6, "billion": 1e9}
WORDS = {w: i for i, w in enumerate("zero one two three four five six seven eight nine ten eleven twelve".split())}
WORDS.update({"single": 1, "dual": 2, "twin": 2, "triple": 3, "both": 2, "once": 1, "twice": 2, "thirteen": 13,
              "fourteen": 14, "fifteen": 15, "sixteen": 16, "twenty": 20, "thirty": 30, "forty": 40, "fifty": 50,
              "hundred": 100, "dozen": 12})
GOOD = ("verified", "verified_text", "flag_quoted", "derived_count")


def quote_numbers(text: str) -> list[float]:
    out = []
    for m in re.finditer(r"(\d[\d,]*(?:\.\d+)?)(?:\s*(thousand|million|billion))?", text):
        try:
            v = float(m.group(1).replace(",", ""))
        except ValueError:
            continue
        out.append(v * SCALE.get((m.group(2) or "").lower(), 1.0))
    out += [float(WORDS[w]) for w in re.findall(r"[a-z]+", text.lower()) if w in WORDS]
    return out


def value_number(value: str) -> float | None:
    """The number of a model value (`5556.5 [kg]`, `37.0 * WH`, `3`, `2.0e5`); None for a text value."""
    m = re.search(r"-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?", value.replace(",", ""))
    if not m or re.fullmatch(r"\s*\"?[A-Za-z]", value[:2]):
        return None
    return float(m.group(0))


def _listed(text: str) -> set[int]:
    """How many things the text lists: its distinct numbers, and its comma / `and` separated items."""
    nums = len(set(re.findall(r"\b\d+\b", text)))
    items = len([x for x in re.split(r",|;|\band\b|\bor\b", text) if x.strip()])
    return {nums, items}


def close(a: float, b: float, tol: float = 0.005) -> bool:
    return a == b or (b != 0 and abs(a - b) / abs(b) <= tol)


def number_in(v: float, nums: list[float]) -> bool:
    for q in nums:
        if close(v, q) or close(abs(v), q):
            return True
        for f in FACTORS:
            if close(v, q * f) or close(v, q / f):
                return True
    # a sum of two stated parts (`58 ft 5 in` stored as one length)
    return any(close(v, a * f1 + b * f2) for a in nums for b in nums if a != b
               for f1, f2 in ((0.3048, 0.0254), (1.0, 1 / 12), (3600.0, 60.0), (60.0, 1.0), (24.0, 1.0)))


@lru_cache(maxsize=512)
def _lines(path: str) -> tuple[str, ...]:
    return tuple(Path(path).read_text(encoding="utf-8").splitlines())


def _canon(text: str) -> str:
    return " ".join(gr.prose(text).replace("\\", "").split()).lower()


def find_quote(wiki: Path, src: dict) -> tuple[str, str]:
    """(status, the line text) for one source."""
    f = wiki / src["path"]
    if not f.is_file():
        return "quote_not_on_line", ""
    lines = _lines(str(f))
    q = _canon(src["quote"])
    n = src["line"]
    if 0 < n <= len(lines) and q in _canon(lines[n - 1]):
        return "on_line", lines[n - 1]
    for k in range(max(1, n - 3), min(len(lines), n + 3) + 1):
        if q in _canon(lines[k - 1]):
            return "quote_near_line", lines[k - 1]
    for k, line in enumerate(lines, 1):
        if q in _canon(line):
            src["found_line"] = k
            return "quote_moved", line
    return "quote_not_on_line", ""


def check_fact(f: dict, wiki: Path) -> dict:
    if not f.get("sources"):
        return {"status": "no_source"}
    v = value_number(f["value"])
    best = None
    for src in f["sources"]:
        where, line = find_quote(wiki, src)
        if where == "quote_not_on_line":
            best = best or {"status": where, "source": src}
            continue
        if f["value"].strip().lower() in ("true", "false"):
            st = "flag_quoted"  # a flag's only support is the line that states the thing it flags
        elif v is None:
            literal = f["value"].split("::")[-1].strip('"')
            compact = re.sub(r"[^a-z0-9]", "", gr.prose(src["quote"]).lower())
            words = [w for w in gr.norm(" ".join(gr.camel_words(literal)) or literal).split() if len(w) > 2]
            ok = (re.sub(r"[^a-z0-9]", "", literal.lower()) in compact
                  or bool(words) and all(w in compact for w in words))
            st = "verified_text" if ok else "value_not_in_quote"
        else:
            text = gr.prose(src["quote"])
            st = "verified" if number_in(v, quote_numbers(text)) else "value_not_in_quote"
            if st != "verified" and v == int(v) and 0 < v <= 30 and int(v) in _listed(text):
                st = "derived_count"  # a count of the things the quote lists ("12, 13 and 14" -> 3)
        if st in GOOD and where in ("quote_near_line", "quote_moved"):
            st = where
        res = {"status": st, "source": src}
        if st in GOOD:
            return res
        if best is None or best["status"] == "quote_not_on_line":
            best = res
    return best


def check(model: Path, wiki: Path) -> dict:
    fs = [f for f in lg.facts(mi.load(model)) if f["relation"] == "has_value"]
    rows = [dict(check_fact(f, wiki), id=f["id"], key=f["key"], subject=f["subject"], value=f["value"]) for f in fs]
    by = {}
    for r in rows:
        by[r["status"]] = by.get(r["status"], 0) + 1
    good = sum(by.get(s, 0) for s in GOOD)
    quotes = check_quotes(model, wiki)
    return {"values": len(rows), "verified": good, "truth": round(good / len(rows), 3) if rows else 1.0,
            "by_status": by, "rows": rows, "quotes": quotes}


def check_quotes(model: Path, wiki: Path) -> dict:
    """Every `Source:` quote of the model (values, parts, features, behaviour): is it on its cited line?"""
    ix = mi.load(model)
    by: dict[str, int] = {}
    bad = []
    for path, line, quote in sorted(set(ix["quotes"])):
        where, _ = find_quote(wiki, {"path": path, "line": line, "quote": quote})
        by[where] = by.get(where, 0) + 1
        if where not in ("on_line",):
            bad.append({"path": path, "line": line, "quote": quote, "status": where})
    return {"n": sum(by.values()), "by_status": by, "misplaced": len(bad), "bad": bad}


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--show", choices=("bad", "all", "none"), default="bad")
    a = ap.parse_args()
    res = check(a.model, a.wiki)
    if a.json:
        print(json.dumps(res, indent=1))
        return
    print(f"truth: {res['verified']}/{res['values']} values stated on their cited line ({res['truth']:.0%}); "
          + ", ".join(f"{k} {v}" for k, v in sorted(res["by_status"].items())))
    q = res["quotes"]
    print(f"quotes: {q['n'] - q['misplaced']}/{q['n']} Source quotes on their cited line"
          + (f"; misplaced {q['misplaced']}" if q["misplaced"] else ""))
    if a.show != "none":
        for b in q["bad"]:
            print(f"  quote {b['status']:<18} {b['path']}:{b['line']} \"{b['quote'][:90]}\"")
    for r in res["rows"]:
        if a.show == "all" or (a.show == "bad" and r["status"] not in GOOD):
            s = r.get("source") or {}
            print(f"  {r['status']:<18} {r['subject']} = {r['value']}  <- {s.get('path', '')}:{s.get('line', '')} "
                  f"\"{s.get('quote', '')[:80]}\"")


if __name__ == "__main__":
    main()
