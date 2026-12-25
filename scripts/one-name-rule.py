#!/usr/bin/env python3
"""Refuses code that cuts a qualified name short by itself (`rsplit("::")`).

`Left::Motor` and `Right::Motor` are two things. The rule for which one a name means is in
crates/sysml-ir (scope.rs), and so is the function that cuts a name (names.rs, `last`). Copies of it
were the cause of wrong results: see docs/plans/2026-12-25-architecture/REVIEW.md."""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CUT = re.compile(r'\brsplit(_once|n)?\(\s*(\d+,\s*)?"::"|\bsplit\("::"\)\s*\.last\(\)|\brfind\("::"\)')
ALLOWED = {
    "crates/sysml-ir/src/names.rs": "the shared function",
    "crates/sysml-ir/src/scope.rs": "the rule itself",
    "crates/sysml-emit/src/resolve.rs": "walks up from a package to the ones around it",
    "crates/sysml-macros/src/values.rs": "names of units and of Rust types",
    "crates/sysml-macros/src/units_check.rs": "names of units and of Rust types",
}


def main():
    found = []
    for path in sorted(ROOT.glob("crates/*/src/**/*.rs")):
        name = str(path.relative_to(ROOT))
        text = path.read_text()
        if name not in ALLOWED:
            found += [f"{name}:{text.count(chr(10), 0, m.start()) + 1}" for m in CUT.finditer(text)]
    for place in found:
        print(f"{place}: cuts a qualified name; use sysml_ir::names::last on a model from sysml_ir::scope")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
