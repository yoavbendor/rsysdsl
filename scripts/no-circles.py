#!/usr/bin/env python3
"""No circles: the modules of a crate that is split by task can be read one after the other.

A module uses another one if it names `crate::<module>`. Tests do not count.
"""
import re
import sys
from graphlib import CycleError, TopologicalSorter
from pathlib import Path

CRATES = ["sysml-emit", "sysml-analyze", "sysml-view"]
ROOT = Path(__file__).resolve().parent.parent / "crates"


def uses(crate: str) -> dict[str, set[str]]:
    files = {f.stem: f for f in (ROOT / crate / "src").glob("*.rs") if f.stem != "lib"}
    found = {}
    for name, file in files.items():
        code = file.read_text().split("#[cfg(test)]")[0]
        code = re.sub(r"^\s*//.*$", "", code, flags=re.M)
        named = set(re.findall(r"\bcrate::(\w+)", code))
        if other := named - files.keys():
            sys.exit(f"{crate}: {name} names {', '.join(sorted(other))} by the root: name the module")
        found[name] = named - {name}
    return found


for crate in CRATES:
    try:
        order = list(TopologicalSorter(uses(crate)).static_order())
    except CycleError as e:
        sys.exit(f"{crate}: a circle: {' <- '.join(e.args[1])}")
    print(f"{crate}: {len(order)} modules, no circle")
