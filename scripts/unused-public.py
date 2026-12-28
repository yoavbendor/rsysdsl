#!/usr/bin/env python3
"""Public code that nobody uses, or only its own tests.

rustc reports unused private code, but not unused public code: another crate might use it. All of our
crates are here, so this looks: a public item of crates/*/src whose name is in no other line of Rust
code is unused. Comments do not count, but their code examples do. Neither count `use` lines and the
tests of our crates. The examples and their tests count: they show what a model elsewhere uses.
By name only: an unused item that shares its name with a used one is missed.

tests/unused-public.txt lists the exceptions, each with its reason: `crate name  # reason`, or
`crate src/file.rs  # reason` for all of a file.
"""
import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tests/unused-public.txt"
ITEM = re.compile(
    r"^\s*pub (?:const |async |unsafe )*(?P<kind>fn|struct|enum|trait|type|const|static|mod|union) (?P<name>\w+)"
)
USE = re.compile(r"^\s*(?:pub(?:\([^)]*\))? )?use ")
COMMENT = re.compile(r"\s*//")
TEST = re.compile(r"^\s*#\[(?:cfg\(test\)|test\])")
LITERAL = re.compile(r"'(?:\\.|[^'\\])'|\"(?:\\.|[^\"\\])*\"")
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
            yield ""
            continue
        yield code(line, example)


def item_end(lines: list[str], start: int) -> int:
    """The line after the item that starts at `start`: after its braces, or its `;`."""
    depth, opened = 0, False
    for n in range(start, len(lines)):
        bare = LITERAL.sub("", lines[n])
        depth += bare.count("{") - bare.count("}")
        opened = opened or "{" in bare
        if (opened and depth <= 0) or (not opened and bare.rstrip().endswith(";")):
            return n + 1
    return len(lines)


def without(lines: list[str], what: re.Pattern) -> list[str]:
    """The lines with each item that `what` starts left empty."""
    out, n = list(lines), 0
    while n < len(out):
        end = item_end(out, n) if what.match(out[n]) else n
        out[n:end] = [""] * (end - n)
        n = max(end, n + 1)
    return out


def scan() -> tuple[Counter, list[tuple[str, str, str, int]]]:
    """In how many lines each word is, and the public items: crate, name, file, line."""
    count: Counter = Counter()
    imports: set[str] = set()
    module_names: set[str] = set()
    items = []
    for top in ("crates", "examples"):
        for path in sorted((ROOT / top).rglob("*.rs")) + sorted((ROOT / top).rglob("*.rs.tmpl")):
            crate, *inside = path.relative_to(ROOT / top).parts
            if "target" in inside or (top == "crates" and inside[0] == "tests"):
                continue
            text = list(lines_of(path))
            comments = {n for n, x in enumerate(path.read_text().splitlines(), 1) if COMMENT.match(x)}
            imports.update(word for line in text if USE.match(line) for word in WORD.findall(line))
            lines = without(text, USE)
            if top == "crates":
                lines = without(lines, TEST)
            for n, line in enumerate(lines, 1):
                count.update(set(WORD.findall(line)))
                item = ITEM.match(line)
                if item and top == "crates" and inside[0] == "src" and n not in comments:
                    # A module is used by the `use` lines that name it; anything else by a call.
                    if item["kind"] == "mod":
                        module_names.add(item["name"])
                    items.append((crate, item["name"], "/".join(inside), n))
    count.update(imports & module_names)
    return count, items


def exceptions() -> set[tuple[str, str]]:
    entries = (line.partition("#")[0].split() for line in KNOWN.read_text().splitlines())
    return {tuple(entry) for entry in entries if entry}


def main() -> int:
    count, items = scan()
    known, needed, bad = exceptions(), set(), 0
    for crate, name, file, line in items:
        if count[name] != 1:
            continue
        listed = {(crate, name), (crate, file)} & known
        needed |= listed
        if not listed:
            bad += 1
            print(f"crates/{crate}/{file}:{line}: `{name}` is public and unused, or only tests use "
                  "it: delete it, use it, or list it")
    for entry in sorted(known - needed):
        print(f"{KNOWN.name}: `{' '.join(entry)}` is used or gone: remove the entry")
    print(f"{len(items)} public items, {len(known)} exceptions listed")
    return bad != 0 or known != needed


if __name__ == "__main__":
    sys.exit(main())
