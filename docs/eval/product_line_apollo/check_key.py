#!/usr/bin/env python3
"""Score an Apollo product-line model (emitted .sysml) against the hand key.

Usage: check_key.py <model.sysml> [--rsysdsl <bin>] [--sources]

The key is structural, so it holds whatever names the modeler chose for modules: each
mission type must (or must not) carry hardware whose module or variant name matches a
keyword. Products must be named Mission<Type> (MissionC, MissionCPrime, ... MissionJ).
Also requires: lint clean with no PL errors/warnings.

Rules (scored apart from the key, so older scores stay comparable): a feature that brings the
rover requires one that brings the LM, and the Saturn IB and Saturn V stage features exclude
each other. A rule is n/a when the model keeps that hardware out of features (a product-specific
rover, launch vehicles as module variants), since then there is no feature to state it on.
With --sources: every attribute with a value has a doc with "Source:" or "TBD".
Exit 0 when every check passes.
"""
import json
import re
import subprocess
import sys

# keyword -> regex on the lower-cased alphanumeric module/variant name
HW = {
    "S-IB": r"sib(?!.*sivb)|s1b|saturnib|s1stageib|firststageib",
    "S-IC": r"sic|s1c|saturnic|saturnvfirst|saturnv1st|s1stagev|firststagev",
    "S-II": r"sii(?!b)|s2(?!b)|saturnii(?!b)|saturnvsecond|saturnv2nd",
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


def hw_of(names):
    """Hardware keywords for a set of module/variant names."""
    found = set()
    for n in names:
        key = re.sub(r"[^a-z0-9]", "", n.split(":")[-1].lower())
        # the usage name counts too ("sIc: SaturnFirstStage")
        for k in {key} | {re.sub(r"[^a-z0-9]", "", u.lower()) for u in n.split(":")[:-1]}:
            found |= {hw for hw, rx in HW.items() if re.search(rx, k)}
        if re.search(r"saturnv(?!.*(first|second|third|stage))", key):
            found |= {"S-IC", "S-II"}
        if re.search(r"saturnib(?!.*(first|second|stage))", key):
            found.add("S-IB")
    if "J-class LM" in found:
        found.add("LM")
    return found


def rules(matrix):
    """(ok or None for n/a, description) per product-line rule."""
    feats = {f["feature"]: f for f in matrix.get("features", [])}
    hw = {name: hw_of(f["modules"]) for name, f in feats.items()}

    def closure(name):
        seen, todo = set(), [name]
        while todo:
            f = feats.get(todo.pop())
            if not f or f["feature"] in seen:
                continue
            seen.add(f["feature"])
            todo += f.get("requires", []) + ([f["variant_of"]] if f.get("variant_of") else [])
        return seen

    out = []
    rover = [n for n, h in hw.items() if "LRV" in h]
    if not rover:
        out.append((None, "rover feature requires the LM (n/a: no feature brings the rover)"))
    for n in rover:
        ok = any("LM" in hw.get(m, set()) for m in closure(n))
        out.append((ok, f"{n} (rover) requires an LM feature"))
    sib = [n for n, h in hw.items() if "S-IB" in h]
    sv = [n for n, h in hw.items() if h & {"S-IC", "S-II"}]
    if not sib or not sv:
        out.append((None, "Saturn IB and Saturn V features exclude each other (n/a: not both features)"))
    def line(name):  # a feature and the features it is a variant of (an exclusion covers variants)
        out = []
        while name in feats and name not in out:
            out.append(name)
            name = feats[name].get("variant_of")
        return out

    def excl(x, y):
        return any(b in feats[a].get("excludes", []) for a in line(x) for b in line(y))

    for a in sib:
        for b in sv:
            ok = excl(a, b) or excl(b, a)
            out.append((ok, f"{a} (S-IB) and {b} (S-IC/S-II) exclude each other"))
    return out


# a quoted string may hold ; or { (a default "A; B"), so skip strings as a whole
ATTR = re.compile(r'^\s*attribute\b(?:[^;{"]|"[^"]*")*?(?:\bdefault\b|=)(?:[^;{"]|"[^"]*")*([;{])', re.M)


def sources(text):
    """(ok, attribute line) for each attribute with a value: its body has Source: or TBD."""
    out = []
    for m in ATTR.finditer(text):
        line = m.group(0).strip()
        body = ""
        if m.group(1) == "{":
            depth, i = 1, m.end()
            while depth and i < len(text):
                depth += {"{": 1, "}": -1}.get(text[i], 0)
                i += 1
            body = text[m.end():i]
        out.append(("Source:" in body or "TBD" in body, line.rstrip("{; ")))
    return out


def hardware(matrix, product):
    i = matrix["products"].index(product)
    names = set()
    for row in matrix["rows"]:
        cell = row["cells"][i]
        if cell == "-":
            continue
        names.add(f'{row["usage"]}: {row["module"]}')
        if "->" in cell:
            names.add(cell.split("->")[1].strip())
    return hw_of(names)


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
    rule = rules(matrix)
    for ok, what in rule:
        print({True: "PASS ", False: "FAIL ", None: "N/A  "}[ok] + "rule: " + what)
    scored = [ok for ok, _ in rule if ok is not None]
    src = sources(open(sysml, encoding="utf-8").read()) if "--sources" in args else []
    for ok, what in src:
        if not ok:
            print("FAIL source: " + what)
    print(f"\n{passed}/{len(checks)} key checks pass; PL info: {info}")
    print(f"rules: {sum(scored)}/{len(scored)} ({len(rule) - len(scored)} n/a)")
    if "--sources" in args:
        print(f"sources: {sum(ok for ok, _ in src)}/{len(src)} attributes with a value cite a source or TBD")
    all_ok = passed == len(checks) and all(scored) and all(ok for ok, _ in src)
    sys.exit(0 if all_ok else 1)


if __name__ == "__main__":
    main()
