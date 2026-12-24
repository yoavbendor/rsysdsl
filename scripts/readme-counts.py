#!/usr/bin/env python3
"""The numbers in README.md, counted: `<!-- count NAME -->N<!-- end -->`.

Without arguments: fails when a number is stale. `--update` writes the numbers.
"""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
README = ROOT / "README.md"
MARK = re.compile(r"(<!-- count (\w+) -->).*?(<!-- end -->)")
FOLDERS = ("crates", "examples", "tests")


def tracked(pattern: str) -> list:
    """The files of the repository that match, without those of other projects."""
    names = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", pattern], cwd=ROOT, check=True,
                           capture_output=True, text=True).stdout.splitlines()
    return [ROOT / n for n in names if n.split("/")[0] in FOLDERS + ("golden", "docs")]


def tests() -> int:
    files = (f.read_text() for f in tracked("*.rs"))
    return sum(len(re.findall(r"^\s*#\[test\]$", text, re.M)) for text in files)


COUNTS = {
    "commands": lambda: len(re.findall(r"^\| `", (ROOT / "docs/COMMANDS.md").read_text(), re.M)),
    "tests": tests,
    "refusals": lambda: len([f for f in tracked("*.stderr") if f.parent.name == "ui"]),
    "golden": lambda: len([f for f in tracked("golden/**") if f.name not in ("hashes.txt", "instructions.json")])
    + len((ROOT / "golden/hashes.txt").read_text().splitlines()),
}


def main() -> int:
    old = README.read_text()
    new = MARK.sub(lambda m: f"{m[1]}{COUNTS[m[2]]():,}{m[3]}", old)
    if "--update" in sys.argv:
        README.write_text(new)
    elif new != old:
        stale = [a for a, b in zip(old.splitlines(), new.splitlines()) if a != b]
        print("README.md has stale numbers; run scripts/readme-counts.py --update:", *stale, sep="\n  ")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
