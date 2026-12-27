#!/usr/bin/env python3
"""Every example that builds a complete model has the line `sysml_checks!` for it.

The line makes `cargo test` check the model and lets its emit program write it. A function that
builds a model is `fn <name>() -> Model` or `-> Network`; its line is in the same file. A `const`
cannot stand in for the line: only `sysml_checks!(<name>..)` or `sysml_checks!(mod x = <name>..)`
counts, and not in a comment.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PLACES = ["examples/*/src/**/*.rs", "examples/*/models/*.rs", "docs/eval/*/golden/src/*.rs", "crates/*/templates/**/lib.rs.tmpl",
          "crates/*/templates/**/product_line.rs.tmpl"]
BUILDER = re.compile(r"^\s*pub fn (\w+)\(\)\s*->\s*(?:\w+::)*(Model|Network)\b", re.M)
LINE = re.compile(r"\bsysml_checks!\(\s*(?:mod\s+\w+\s*=\s*)?(\w+)")
PACKAGE = {"Model": "sysml_emit", "Network": "sysml_net"}


def missing(text):
    """The builders without a line, each with the kind of model it builds."""
    code = re.sub(r"^\s*//.*$", "", text, flags=re.M)
    checked = set(LINE.findall(code))
    return [(name, kind) for name, kind in BUILDER.findall(code) if name not in checked]


def main():
    files = sorted({f for place in PLACES for f in ROOT.glob(place)})
    found = [(f, *m) for f in files for m in missing(f.read_text())]
    for file, name, kind in found:
        print(f"{file.relative_to(ROOT)}: add `{PACKAGE[kind]}::sysml_checks!({name});` after the function `{name}`")
    models = sum(len(BUILDER.findall(f.read_text())) for f in files)
    print(f"{models} models, {len(found)} without the line")
    return 1 if found or not models else 0


if __name__ == "__main__":
    sys.exit(main())
