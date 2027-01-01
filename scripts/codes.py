#!/usr/bin/env python3
"""Every code that the source gives a finding is in `crates/sysml-ir/src/codes.rs`.

The debug assertion of each producer catches a code that a test reaches; this finds one that no test
does. It reads the literals that stand where a code is given, so a code that is built at run time is
left to the assertion.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TABLE = ROOT / "crates/sysml-ir/src/codes.rs"
CRATES = ("sysml-analyze", "sysml-micro", "sysml-cli")
# A literal right where a code is expected: a field, or the first argument of a constructor.
GIVEN = re.compile(
    r'(?:\b(?:code|rule): |MicroDiagnostic::(?:error|warning|info)\(|\blet rule = )'
    r'\s*"([A-Za-z][\w-]*)"'
)


def main() -> int:
    known = set(re.findall(r'^\s+"([\w-]+)" "', TABLE.read_text(), re.M))
    unknown = []
    for crate in CRATES:
        for path in sorted((ROOT / "crates" / crate / "src").rglob("*.rs")):
            text = re.split(r"#\[cfg\(test\)\]\s*\n\s*mod ", path.read_text())[0]
            for found in GIVEN.finditer(text):
                if found[1] not in known:
                    line = text.count("\n", 0, found.start()) + 1
                    unknown.append(f"{path.relative_to(ROOT)}:{line}: {found[1]}")
    if unknown:
        print("codes that sysml-ir/src/codes.rs does not have:")
        print("\n".join(unknown))
        return 1
    print(f"{len(known)} codes in the table")
    return 0


if __name__ == "__main__":
    sys.exit(main())
