#!/usr/bin/env python3
"""Score an Apollo product-line model (emitted .sysml) against the hand key.

Usage: check_key.py <model.sysml> [--rsysdsl <bin>]

The key is structural, so it holds whatever names the modeler chose for modules: each
mission type must (or must not) carry hardware whose module or variant name matches a
keyword. Products must be named Mission<Type> (MissionC, MissionCPrime, ... MissionJ).
Also requires: lint clean with no PL errors/warnings. Exit 0 when every check passes.
"""
import json
import re
import subprocess
import sys

# keyword -> regex on the lower-cased alphanumeric module/variant name
HW = {
    "S-IB": r"sib(?!.*sivb)|s1b|saturnib",
    "S-IC": r"sic|s1c|saturnvfirst|saturnv1st",
    "S-II": r"sii(?!b)|s2(?!b)|saturnvsecond|saturnv2nd",
    "LM": r"lunarmodule|lunarlander|^lm|lm$",
    "J-class LM": r"extended|jclass",
    "LRV": r"rover|roving|lrv",
    "SIM bay": r"sim|scientificinstrument|instrumentbay",
}
# mission type -> (must have, must not have)
KEY = {
    "MissionC": ({"S-IB"}, {"S-IC", "S-II", "LM", "LRV", "SIM bay"}),
    "MissionCPrime": ({"S-IC", "S-II"}, {"S-IB", "LM", "LRV", "SIM bay"}),
    "MissionD": ({"S-IC", "S-II", "LM"}, {"S-IB", "J-class LM", "LRV", "SIM bay"}),
    "MissionF": ({"S-IC", "S-II", "LM"}, {"S-IB", "J-class LM", "LRV", "SIM bay"}),
    "MissionG": ({"S-IC", "S-II", "LM"}, {"S-IB", "J-class LM", "LRV", "SIM bay"}),
    "MissionH": ({"S-IC", "S-II", "LM"}, {"S-IB", "J-class LM", "LRV", "SIM bay"}),
    "MissionJ": ({"S-IC", "S-II", "J-class LM", "LRV", "SIM bay"}, {"S-IB"}),
}


def run(cmd):
    out = subprocess.run(cmd, capture_output=True, text=True)
    return json.loads(out.stdout) if out.stdout.strip() else {}


def hardware(matrix, product):
    i = matrix["products"].index(product)
    names = set()
    for row in matrix["rows"]:
        cell = row["cells"][i]
        if cell == "-":
            continue
        names.add(row["module"])
        if "->" in cell:
            names.add(cell.split("->")[1].strip())
    found = set()
    for n in names:
        key = re.sub(r"[^a-z0-9]", "", n.lower())
        for hw, rx in HW.items():
            if re.search(rx, key):
                found.add(hw)
    # a whole launch vehicle stands for its stages (a model at launch-vehicle level is not wrong)
    for n in names:
        key = re.sub(r"[^a-z0-9]", "", n.lower())
        if re.search(r"saturnv(?!.*(first|second|third|stage))", key):
            found |= {"S-IC", "S-II"}
        if re.search(r"saturnib(?!.*(first|second|stage))", key):
            found.add("S-IB")
    # a J-class LM is also an LM
    if "J-class LM" in found:
        found.add("LM")
    return found


def main():
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    sysml = args[0]
    rsysdsl = args[args.index("--rsysdsl") + 1] if "--rsysdsl" in args else "rsysdsl"
    matrix = run([rsysdsl, "product-matrix", "--format", "json", "--files", sysml])
    lint = run([rsysdsl, "lint", "--strict", "--files", sysml])
    checks = []
    for product, (must, must_not) in KEY.items():
        if product not in matrix.get("products", []):
            checks.append((False, f"{product}: missing product"))
            continue
        hw = hardware(matrix, product)
        for h in sorted(must):
            checks.append((h in hw, f"{product} has {h}"))
        for h in sorted(must_not):
            checks.append((h not in hw, f"{product} has no {h}"))
    extra = [p for p in matrix.get("products", []) if p not in KEY]
    checks.append((not extra, f"no extra products {extra}"))
    pl = [f["code"] for f in lint.get("findings", []) if f["code"].startswith("PL") and f["severity"] != "info"]
    checks.append((lint.get("clean") is True and not pl, f"lint clean, no PL errors/warnings {pl}"))
    info = [f["code"] for f in lint.get("findings", []) if f["code"].startswith("PL") and f["severity"] == "info"]
    for ok, what in checks:
        print(("PASS " if ok else "FAIL ") + what)
    passed = sum(ok for ok, _ in checks)
    print(f"\n{passed}/{len(checks)} checks pass; PL info: {info}")
    sys.exit(0 if passed == len(checks) else 1)


if __name__ == "__main__":
    main()
