#!/usr/bin/env python3
"""Public code that nobody uses.

rustc reports unused private code, but not unused public code: another crate might use it. All of our
crates are here, so this looks: a public item of crates/*/src whose name is in no other line of Rust
code (comments apart, and their code examples counted) is unused. By name only: an unused item that
shares its name with a used one is missed.

tests/unused-public.txt lists the exceptions, each with its reason: `crate name  # reason`.
"""
import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tests/unused-public.txt"
ITEM = re.compile(
    r"^\s*pub (?:const |async |unsafe )*(?:fn|struct|enum|trait|type|const|static|mod|union) (\w+)"
)
WORD = re.compile(r"\w+")


def code(line: str, example: bool) -> str:
    """The line without its comment; the text of a code example in a comment is code."""
    comment = re.match(r"\s*//[/!] ?(.*)", line)
    if comment:
        return comment[1] if example else ""
    return re.sub(r"(^|\s)//.*", "", line)


def lines_of(path: Path):
    example = False
    for line in path.read_text().splitlines():
        if re.match(r"\s*//[/!]\s*```", line):
            example = not example
            continue
        yield code(line, example)


def main() -> int:
    count: Counter = Counter()
    items = []
    for top in ("crates", "examples"):
        for path in sorted((ROOT / top).rglob("*.rs")):
            if "target" in path.parts:
                continue
            crate, *inside = path.relative_to(ROOT / top).parts
            for n, line in enumerate(lines_of(path), 1):
                count.update(set(WORD.findall(line)))
                item = ITEM.match(line)
                if item and top == "crates" and inside[0] == "src":
                    items.append((crate, item[1], f"{path.relative_to(ROOT)}:{n}"))
    known = {}
    for line in KNOWN.read_text().splitlines():
        entry, _, reason = line.partition("#")
        if entry.strip():
            known[tuple(entry.split())] = reason.strip()
    unused = {(crate, name): at for crate, name, at in items if count[name] == 1}
    for key, at in sorted(unused.items()):
        if key not in known:
            print(f"{at}: `{key[1]}` is public and unused: delete it, use it, or list it")
    for key in sorted(known.keys() - unused.keys()):
        print(f"{KNOWN.name}: `{' '.join(key)}` is used or gone: remove the entry")
    bad = len(unused.keys() ^ known.keys())
    print(f"{len(items)} public items, {len(unused)} unused, {len(known)} of them listed")
    return bad != 0


if __name__ == "__main__":
    sys.exit(main())
