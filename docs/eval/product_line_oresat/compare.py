"""Compare OreSat product-line runs with the golden model (golden/, hand-written from the same sources).
Usage: compare.py golden <run_id>... [--models DIR] [--logs DIR] [--json OUT]   ("golden" is ./golden)
Each run is scored by score.py (card counts against cards.csv) and then against the golden model on:
  placement  each card kind in the core or in a feature, as in the golden model (10 kinds)
  feature    each feature card kind on the same products as in the golden model (4 kinds)
  variants   OreSat1's battery, solar and ADCS cards adapted to another module (the MCX-N processor; 3)
  values     the golden model's sourced values found as attribute defaults (8 facts)
Prints a markdown table, one row per run, the golden model first."""
import argparse, json, re, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, "/home/user/docmem/docs/eval/2026-12-06-product-corpora/harness")
from oresat_cards import kind  # noqa: E402

GOLDEN_CORE = {"c3", "battery", "solar", "star_tracker", "gps", "adcs", "dxwifi"}
GOLDEN_FEATURE = {"solar": {"oresat0_5", "oresat1"}, "rw": {"oresat0_5", "oresat1"},
                  "cfc_processor": {"oresat0_5", "oresat1"}, "diode_test": {"oresat0_5"}}
KINDS = sorted(GOLDEN_CORE | set(GOLDEN_FEATURE))
MCXN = ("battery", "solar", "adcs")


def mission(product: str):
    t = re.sub(r"(?<=[a-z])(?=[A-Z0-9])", "_", product).lower()
    if re.search(r"0[._]?5|0point5|zero_?five", t):  # OreSat05, OreSat0_5, OreSat0.5
        return "oresat0_5"
    if re.search(r"0(?!\d)", t):
        return "oresat0"
    return "oresat1"  # "OreSat1" or "OreSat", the name its own page uses


def placement(matrix: dict) -> dict:
    """Which kinds sit in the core, which features carry a kind, on which products, and OreSat1's adaptations."""
    missions = [mission(p) for p in matrix["products"]]
    core, feat, adapted = set(), {}, set()
    for row in matrix["rows"]:
        k = kind(row["usage"]) or kind(row["module"])
        if not k:
            continue
        if k == "cfc_sensor":
            k = "cfc_processor"
        if row["layer"] == "core":
            core.add(k)
        else:
            feat.setdefault(k, set()).update(m for m, c in zip(missions, row["cells"]) if c != "-")
        for m, c in zip(missions, row["cells"]):
            if m == "oresat1" and "->" in c:
                adapted.add(k)
    ok_place = sum(1 for k in KINDS if (k in core) == (k in GOLDEN_CORE) and (k in feat) == (k in GOLDEN_FEATURE))
    ok_feat = sum(1 for k, ps in GOLDEN_FEATURE.items() if feat.get(k) == ps)
    return {"placement": ok_place, "feature_products": ok_feat, "variants": sum(k in adapted for k in MCXN),
            "core": sorted(core), "features": {k: sorted(v) for k, v in feat.items()}}


def structs(src: str) -> dict:
    """Struct name -> its body, for the attribute checks."""
    out = {}
    for m in re.finditer(r"pub struct (\w+)\s*\{", src):
        depth, i = 1, m.end()
        while depth and i < len(src):
            depth += {"{": 1, "}": -1}.get(src[i], 0)
            i += 1
        out[m.group(1)] = src[m.end():i]
    return out


def attrs(body: str):
    """(attribute line, field name) for every valued attribute; comments dropped."""
    lines = [l for l in body.splitlines() if not l.strip().startswith("//")]
    for i, l in enumerate(lines):
        if "sysml::attr(" in l and "default" in l:
            field = next((re.search(r"pub (\w+)", n).group(1) for n in lines[i + 1:i + 3]
                          if re.search(r"pub (\w+)", n)), "")
            yield l, field


def values(src: str) -> dict:
    """The golden model's sourced values, looked up as attribute defaults in a run's code."""
    ss = structs(src)

    def has(struct_rx, field_rx, value_rx):
        return any(re.search(struct_rx, s, re.I) and re.search(field_rx, f, re.I) and re.search(value_rx, l)
                   for s, b in ss.items() for l, f in attrs(b))

    code = "\n".join(l for l in src.splitlines() if not l.strip().startswith("//"))
    facts = {
        "oresat0_orbit_525km": has(r"ore_?sat_?0$|oresat0(?!_?5)", r"orbit|alt", r"\b525\b|525000"),
        "oresat0_5_orbit_510km": has(r"0_?5", r"orbit|alt", r"\b510\b|510000"),
        "battery_37_38wh": has(r"batt|core|ore", r"cap|energ|batt|wh", r"\b3[78](\.0)?\s*\*\s*WH|133200|136800"),
        "battery_7_2v": has(r"batt", r"volt", r"\b7\.2\b"),
        "solar_2w": has(r"solar", r"pow|watt|output", r"default\s*=\s*2(\.0)?\b"),
        "solar_cell_30pct": has(r"solar", r"eff", r"\b0?\.30?\b|\b30(\.0)?\b"),
        "c3_16gb": has(r"c3|computer|obc", r"emmc|stor|mem|gb", r"\b16(\.0)?\b|16\s*\*\s*GB"),
        "processor_mcxn": bool(re.search(r"mcx", code, re.I)),
    }
    return {"values": sum(facts.values()), "facts": facts}


def src_of(crate: Path) -> str:
    return "\n".join(p.read_text() for p in sorted((crate / "src").glob("*.rs")) if p.name != "lib.rs")


def score_run(run: str, models: Path, runs: Path, rsysdsl: str) -> dict:
    crate = HERE / "golden" if run == "golden" else models / run
    s = json.loads(subprocess.run([sys.executable, str(HERE / "score.py"), str(crate), str(runs / run)],
                                  capture_output=True, text=True, check=True).stdout.strip().splitlines()[-1])
    sysml = crate / "target" / "model.sysml"
    if not s["satellite_defs"].get("oresat1"):  # named "OreSat", as its page does: score it as OreSat1
        tmp = Path(tempfile.mkdtemp()) / "model.sysml"
        tmp.write_text(re.sub(r"\bOreSat\b", "OreSat1", sysml.read_text()))
        cards = json.loads(subprocess.run([sys.executable, "/home/user/docmem/docs/eval/2026-12-06-product-corpora/"
                                           "harness/oresat_cards.py", str(tmp),
                                           "/home/user/work/oresat/oresat-configs/oresat_configs"],
                                          capture_output=True, text=True, check=True).stdout)
        s["card_count_f1_as_oresat1"] = cards["card_count_f1"]
        shutil.rmtree(tmp.parent)
    mx = json.loads(subprocess.run([rsysdsl, "product-matrix", "--format", "json", "--files", str(sysml)],
                                   capture_output=True, text=True, check=True).stdout)
    s.update(placement(mx))
    s.update(values(src_of(crate)))
    return s


def table(rows: list[dict]) -> str:
    head = ("| run | model | finished | card F1 | exact 0 / 0.5 / 1 | placement /10 | feature products /4 | "
            "OreSat1 variants /3 | golden values /8 | valued attrs | sources | TBDs | steps | cost |")
    out = [head, "|" + "---|" * (head.count("|") - 1)]
    for r in rows:
        f1 = f"{r['card_count_f1']}" + (f" ({r['card_count_f1_as_oresat1']} as OreSat1)"
                                         if "card_count_f1_as_oresat1" in r else "")
        ex = " / ".join(r["exact"].get(m, "-") for m in ("oresat0", "oresat0_5", "oresat1"))
        out.append(f"| {r['run']} | {r.get('model') or 'golden (hand)'} | {'yes' if r.get('finished') else '-'} | "
                   f"{f1} | {ex} | {r['placement']} | {r['feature_products']} | {r['variants']} | {r['values']} | "
                   f"{r['valued_attrs']} | {r['sources']} | {r['tbds']} | {r.get('steps') or '-'} | "
                   f"{'$%.2f' % r['usd'] if r.get('usd') else '-'} |")
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("runs", nargs="+")
    ap.add_argument("--models", type=Path, default=Path("/home/user/work/models"))
    ap.add_argument("--logs", type=Path, default=Path("/home/user/work/runs"))
    ap.add_argument("--rsysdsl", default=str(HERE.parents[2] / "target" / "release" / "rsysdsl"))
    ap.add_argument("--json", type=Path)
    a = ap.parse_args()
    rows = [score_run(r, a.models, a.logs, a.rsysdsl) for r in a.runs]
    if a.json:
        a.json.write_text("\n".join(json.dumps(r) for r in rows) + "\n")
    print(table(rows))


if __name__ == "__main__":
    main()
