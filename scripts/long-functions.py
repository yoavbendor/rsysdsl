#!/usr/bin/env python3
"""No new function over 60 lines.

tests/long-functions.txt lists those that are longer, with their length: they may only get shorter.
After shortening one: `scripts/long-functions.py --update`, which refuses to add or to lengthen.
Lines are counted from `fn` to the closing brace, as formatted, without blank lines, comments and
`#[allow]`.
Data written as code (one macro call or literal) counts as well; tests do not.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tests/long-functions.txt"
LIMIT = 60
FN = re.compile(r"^(\s*)(?:pub(?:\([^)]*\))? )?(?:const |async |unsafe )*fn (\w+)")
TYPE = re.compile(r"^(?:unsafe )?(?:impl|trait)\b(?:<.*?>)?\s*(?:.*\bfor )?([\w:]+)")


def functions(path: Path):
    """Name and length of each function outside tests. rustfmt puts the closing brace of an item
    in the column of its first word."""
    lines = path.read_text().splitlines()
    owner, skip_until = "", None
    for i, line in enumerate(lines):
        if skip_until is not None:
            if line.rstrip() == skip_until:
                skip_until = None
            continue
        if line.strip() == "#[cfg(test)]" and i + 1 < len(lines) and "mod " in lines[i + 1]:
            if lines[i + 1].rstrip().endswith("{"):
                skip_until = line[: len(line) - len(line.lstrip())] + "}"
            continue
        if kind := TYPE.match(line):
            owner = kind[1].split("::")[-1] + "::"
        elif line.startswith("}"):
            owner = ""
        if fn := FN.match(line):
            body, end = [], fn[1] + "}"
            for inner in lines[i:]:
                body.append(inner)
                if inner.rstrip() == end or (len(body) == 1 and inner.rstrip().endswith(("}", ";"))):
                    break
                if inner.rstrip() == fn[1] + ";" or (inner.endswith(";") and "{" not in "".join(body)):
                    break
            code = [x for x in body if x.strip() and not x.strip().startswith(("//", "#[allow("))]
            yield owner + fn[2], len(code)


def main() -> int:
    found = {}
    for path in sorted((ROOT / "crates").glob("*/src/**/*.rs")):
        if path.name == "tests.rs":
            continue
        for name, length in functions(path):
            if length > LIMIT:
                key = f"{path.relative_to(ROOT / 'crates')} {name}"
                found[key] = max(length, found.get(key, 0))
    known = {}
    for line in KNOWN.read_text().splitlines() if KNOWN.exists() else []:
        if line and not line.startswith("#"):
            key, _, length = line.rpartition(" ")
            known[key] = int(length)
    worse = [k for k, n in found.items() if n > known.get(k, LIMIT)]
    better = [k for k, n in known.items() if found.get(k, 0) < n]
    update = "--update" in sys.argv
    if update and (not worse or not known):
        head = "# Functions over 60 lines. The list may only shrink: scripts/long-functions.py --update\n"
        KNOWN.write_text(head + "".join(f"{k} {n}\n" for k, n in sorted(found.items())))
        better = []
    for k in worse if known else []:
        limit = known.get(k)
        print(f"{k}: {found[k]} lines, " + (f"was {limit}" if limit else f"limit {LIMIT}: split it"))
    for k in better:
        print(f"{k}: shorter now; run scripts/long-functions.py --update")
    print(f"{len(found)} functions over {LIMIT} lines, {sum(found.values())} lines in them")
    return bool(worse and known or better)


if __name__ == "__main__":
    sys.exit(main())
