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

# Units: symbol -> (dimension, factor to the SI unit, offset). A quote's number is compared with the model's value
# only through a unit of the same dimension: a mass is never "converted" into a length.
_U = {
    "length": {"m": 1, "km": 1e3, "cm": 1e-2, "mm": 1e-3, "um": 1e-6, "µm": 1e-6, "nm": 1e-9, "ft": 0.3048,
               "feet": 0.3048, "foot": 0.3048, "in": 0.0254, "inch": 0.0254, "inches": 0.0254, "yd": 0.9144,
               "mi": 1609.344, "miles": 1609.344, "mile": 1609.344, "nmi": 1852.0, "NM": 1852.0},
    "mass": {"kg": 1, "g": 1e-3, "mg": 1e-6, "t": 1e3, "tonnes": 1e3, "tonne": 1e3, "lb": 0.45359237,
             "lbs": 0.45359237, "pounds": 0.45359237, "oz": 0.028349523125, "short tons": 907.18474},
    "force": {"N": 1, "kN": 1e3, "MN": 1e6, "lbf": 4.4482216, "kgf": 9.80665},
    "time": {"s": 1, "sec": 1, "seconds": 1, "second": 1, "ms": 1e-3, "us": 1e-6, "µs": 1e-6, "ns": 1e-9,
             "min": 60, "minutes": 60, "minute": 60, "h": 3600, "hr": 3600, "hrs": 3600, "hours": 3600,
             "hour": 3600, "days": 86400, "day": 86400, "week": 604800, "weeks": 604800},
    "temperature": {"K": 1, "°C": 1, "°F": 5 / 9, "C": 1, "F": 5 / 9},
    "pressure": {"Pa": 1, "kPa": 1e3, "MPa": 1e6, "GPa": 1e9, "bar": 1e5, "mbar": 100, "psi": 6894.757,
                 "atm": 101325.0},
    "power": {"W": 1, "mW": 1e-3, "kW": 1e3, "MW": 1e6, "GW": 1e9, "hp": 745.69987},
    "voltage": {"V": 1, "mV": 1e-3, "kV": 1e3},
    "current": {"A": 1, "mA": 1e-3, "uA": 1e-6, "µA": 1e-6, "kA": 1e3},
    "energy": {"J": 1, "kJ": 1e3, "MJ": 1e6, "Wh": 3600, "kWh": 3.6e6, "mAh": 3.6, "Ah": 3600},
    "frequency": {"Hz": 1, "kHz": 1e3, "MHz": 1e6, "GHz": 1e9, "rpm": 1 / 60},
    "speed": {"m/s": 1, "km/h": 1 / 3.6, "kph": 1 / 3.6, "mph": 0.44704, "kn": 0.514444, "knots": 0.514444,
              "ft/s": 0.3048},
    "angle": {"rad": 1, "deg": 0.0174532925, "°": 0.0174532925, "degrees": 0.0174532925},
    "area": {"m^2": 1, "m2": 1, "ft2": 0.09290304, "sq ft": 0.09290304, "km2": 1e6},
    "volume": {"m^3": 1, "m3": 1, "L": 1e-3, "l": 1e-3, "litres": 1e-3, "liters": 1e-3, "ft3": 0.028316846592,
               "cu ft": 0.028316846592, "USgal": 3.785411784e-3, "gal": 3.785411784e-3, "US gal": 3.785411784e-3},
    "data": {"B": 1, "bytes": 1, "kB": 1e3, "KB": 1e3, "MB": 1e6, "GB": 1e9, "TB": 1e12, "KiB": 1024,
             "MiB": 2 ** 20, "GiB": 2 ** 30},
    "rate": {"bps": 1, "kbps": 1e3, "Mbps": 1e6, "Gbps": 1e9, "bit/s": 1},
    "torque": {"N*m": 1, "Nm": 1, "N·m": 1, "lbf*ft": 1.3558179483, "lb-ft": 1.3558179483, "ft-lb": 1.3558179483},
    "flow": {"kg/s": 1, "lb/s": 0.45359237},
    "volume flow": {"m^3/s": 1, "m3/s": 1, "m^3/h": 1 / 3600, "m3/h": 1 / 3600, "L/s": 1e-3, "l/s": 1e-3,
                    "L/min": 1 / 60000, "l/min": 1 / 60000, "lpm": 1 / 60000, "gpm": 3.785411784e-3 / 60},
    "ratio": {"%": 0.01, "percent": 0.01, "ppm": 1e-6},
}
UNITS = {u: (dim, float(f), 0.0) for dim, us in _U.items() for u, f in us.items()}
UNITS.update({"°C": ("temperature", 1.0, 273.15), "C": ("temperature", 1.0, 273.15),
              "°F": ("temperature", 5 / 9, 255.3722222), "F": ("temperature", 5 / 9, 255.3722222)})
# binary readings of decimal data prefixes ("16 MB" of memory is often 16 MiB)
ALT = {"kB": 1024, "KB": 1024, "MB": 2 ** 20, "GB": 2 ** 30}
# only for a quote and a model value whose units are both unknown (a custom unit, a bare table cell): the old
# unit-blind conversions, kept so such values are not all refused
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
    if not m or re.match(r"\s*\"?[A-Za-z]", value):  # text or an enum (`Kind::stm32`), not a number
        return None
    return float(m.group(0))


def _listed(text: str) -> set[int]:
    """How many things the text lists: its distinct numbers, and its comma / `and` separated items."""
    nums = len(set(re.findall(r"\b\d+\b", text)))
    items = len([x for x in re.split(r",|;|\band\b|\bor\b", text) if x.strip()])
    return {nums, items}


def close(a: float, b: float, tol: float = 0.005) -> bool:
    return a == b or (b != 0 and abs(a - b) / abs(b) <= tol)


NUM = re.compile(r"(?<![\w.,])([-−–](?=\d))?(\d[\d,]*(?:\.\d+)?)(?:\s*(thousand|million|billion))?"
                 r"(?:\s*(°\s?[CF]\b|°|%|sq ft|cu ft|US gal|short tons|[A-Za-zµ][A-Za-z0-9µ/^*·-]*))?")
RANGE = re.compile(r"^\s*(?:-|–|—|to|and)\s*$")


def unit_of(token: str | None) -> tuple | None:
    """(dimension, factor, offset) of a unit symbol or word, or None when it is not a unit."""
    if not token:
        return None
    t = token.replace(" ", "") if token.startswith("°") else token
    t = t.rstrip(".,;:)-")
    if t in UNITS:
        return UNITS[t]
    if len(t) > 3 and t.lower() in UNITS:
        return UNITS[t.lower()]
    return None


def quantities(text: str) -> list[tuple[float, tuple | None, str]]:
    """The quote's numbers with their units: (number, unit or None, unit symbol). A range ("91.63-121.43 kN") gives
    its unit to both ends; a minus sign counts only before a number that no digit precedes."""
    text = text.replace("\u2212", "-")
    raw = []
    for m in NUM.finditer(text):
        v = float(m.group(2).replace(",", "")) * SCALE.get((m.group(3) or "").lower(), 1.0)
        if m.group(1) and m.group(1) in "-−":
            v = -v
        raw.append([v, unit_of(m.group(4)), (m.group(4) or "").strip(), m.start(), m.end()])
    for i in range(len(raw) - 2, -1, -1):  # a range's first number takes the unit of the second
        if raw[i][1] is None and raw[i + 1][1] is not None and RANGE.match(text[raw[i][4]:raw[i + 1][3]]):
            raw[i][1], raw[i][2] = raw[i + 1][1], raw[i + 1][2]
    out = [(v, u, sym) for v, u, sym, _, _ in raw]
    for w, nxt in re.findall(r"\b([a-z]+)\b(?=(?:[\s-]+([a-z]+))?)", text.lower()):  # "two weeks", "four"
        if w in WORDS:
            u = unit_of(nxt) if nxt else None
            out.append((float(WORDS[w]), u, nxt if u else ""))
    # a version or revision label states its number: "v13", "rev. 2", "Version 1.1"
    out += [(float(m), None, "") for m in re.findall(r"(?i)\b(?:v|rev\.?\s*|version\s+)(\d+(?:\.\d+)?)\b", text)]
    return out


def model_unit(value: str) -> tuple | None:
    """The unit of a model value (`5556.5 [kg]`, `650.0 [CustomUnitMetadata::ft3]`), or None."""
    m = re.search(r"\[([^\]]+)\]", value)
    return unit_of(m.group(1).split("::")[-1].strip()) if m else None


def _si(q: float, u: tuple) -> float:
    return q * u[1] + u[2]


def value_in_quote(value: str, quote: str) -> bool:
    """Is the model value (number and unit) stated by the quote, as written or converted within one dimension?"""
    v = value_number(value)
    if v is None:
        return False
    vu = model_unit(value)
    qs = quantities(gr.prose(quote))
    for q, qu, sym in qs:
        if qu is None or vu is None:
            if close(v, q):
                return True
        if qu is not None and vu is not None:
            if qu[0] == vu[0] and close(_si(v, vu), _si(q, qu)):
                return True
            if qu[0] == vu[0] and sym in ALT and close(_si(v, vu), q * ALT[sym]):
                return True
        elif qu is not None:  # a dimensionless model value: the number as written or in SI units
            if close(v, q) or close(v, _si(q, qu)) or (sym in ALT and close(v, q * ALT[sym])):
                return True
        elif vu is not None:  # a bare number in the quote: a unit of the model value's dimension
            if any(close(_si(v, vu), _si(q, u)) for u in UNITS.values() if u[0] == vu[0]):
                return True
        elif any(close(v, q * f) or close(v, q / f) for f in FACTORS):
            return True
    # a sum of two stated parts (`58 ft 5 in` stored as one length)
    known = [(q, qu) for q, qu, _ in qs if qu is not None and (vu is None or qu[0] == vu[0])]
    target = _si(v, vu) if vu else v
    return any(close(target, _si(a, ua) + _si(b, ub)) for (a, ua), (b, ub) in zip(known, known[1:])
               if ua[0] == ub[0] and ua != ub)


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
    for k in range(n, min(src.get("to", n), n + 20) + 1):  # the cited line, or any line of a cited range
        if 0 < k <= len(lines) and q in _canon(lines[k - 1]):
            return "on_line", lines[k - 1]
    for k in range(max(1, n - 3), min(len(lines), n + 3) + 1):
        if q in _canon(lines[k - 1]):
            return "quote_near_line", lines[k - 1]
    for k, line in enumerate(lines, 1):
        if q in _canon(line):
            src["found_line"] = k
            return "quote_moved", line
    return "quote_not_on_line", ""


@lru_cache(maxsize=8)
def _vision_ranges(wiki: str) -> dict[str, list[tuple[int, int]]]:
    """{page: [(first line, last line)]} of the sections docmem flags as a model's description of a figure."""
    import wiki_kb
    out: dict[str, list[tuple[int, int]]] = {}
    for sec in wiki_kb.Wiki(Path(wiki)).sections():
        if sec.get("vision"):
            out.setdefault(sec["path"], []).append(sec["lines"])
    return out


def _in_vision(wiki: Path, src: dict) -> bool:
    line = int(src.get("line") or 0)
    return any(a <= line <= b for a, b in _vision_ranges(str(wiki)).get(src["path"], []))


def _signs(text: str) -> str:
    """Also spell a sign that starts a token: "-X side" -> "-X minusX side" (an axis or face named `MinusX`)."""
    return re.sub(r"(?<![A-Za-z0-9])([+-])([A-Za-z0-9]+)",
                  lambda m: m.group(0) + " " + ("plus" if m.group(1) == "+" else "minus") + m.group(2), text)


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
        if _in_vision(wiki, src):
            st = "vision_text"  # a model's description of a figure: check the figure, then cite it
        elif f["value"].strip().lower() in ("true", "false"):
            st = "flag_quoted"  # a flag's only support is the line that states the thing it flags
        elif v is None:
            literal = f["value"].split("::")[-1].strip('"')
            compact = re.sub(r"[^a-z0-9]", "", _signs(gr.prose(src["quote"])).lower())
            words = [w for w in gr.norm(" ".join(gr.camel_words(literal)) or literal).split() if len(w) > 2]
            ok = (re.sub(r"[^a-z0-9]", "", literal.lower()) in compact
                  or bool(words) and all(w in compact for w in words))
            st = "verified_text" if ok else "value_not_in_quote"
        else:
            text = gr.prose(src["quote"])
            st = "verified" if value_in_quote(f["value"], text) else "value_not_in_quote"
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
