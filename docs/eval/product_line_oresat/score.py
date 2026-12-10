"""Score one OreSat modeling run: card counts against each mission's cards.csv, PL lint findings, the
product-line matrix, file sizes, and run cost from agent/transcript logs.
Usage: score.py <crate_dir> <run_log_dir> [--configs DIR] [--rsysdsl BIN]
Prints one JSON object."""
import argparse, gzip, json, re, subprocess, sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CARDS = Path("/home/user/docmem/docs/eval/2026-12-06-product-corpora/harness/oresat_cards.py")
# Haiku 5.5 and 4.5 list prices per million tokens: input, output, cache write, cache read
PRICES = {"claude-haiku-5-5": (1.0, 5.0, 1.25, 0.10), "claude-haiku-4-5": (1.0, 5.0, 1.25, 0.10)}


def emit(crate: Path) -> Path:
    out = crate / "target" / "model.sysml"
    bins = list((crate / "src" / "bin").glob("*.rs"))
    name = "emit-" + crate.name.replace("_", "-")
    toml = (crate / "Cargo.toml").read_text()
    m = re.search(r'name\s*=\s*"(emit-[^"]+)"', toml)
    name = m.group(1) if m else name
    subprocess.run(["cargo", "run", "-q", "--manifest-path", str(crate / "Cargo.toml"), "--bin", name, "--",
                    "-o", str(out), "--omit-std"], check=True, capture_output=True, text=True)
    return out


def cost(log_dir: Path) -> dict:
    tin = tout = cw = cr = 0
    steps, model = 0, None
    tr = log_dir / "transcript.jsonl"
    if not tr.exists() and (log_dir / "transcript.jsonl.gz").exists():
        lines = gzip.open(log_dir / "transcript.jsonl.gz", "rt").read().splitlines()
    else:
        lines = tr.read_text().splitlines() if tr.exists() else []
    for line in lines:
        rec = json.loads(line)
        model = rec.get("model") or model
        u = rec.get("usage") or {}
        if "input_tokens" in u:
            tin += u.get("input_tokens", 0); tout += u.get("output_tokens", 0)
            cw += u.get("cache_creation_input_tokens", 0) or 0; cr += u.get("cache_read_input_tokens", 0) or 0
            steps += rec.get("kind") != "code_review"
    p = PRICES.get(model or "", (1.0, 5.0, 1.25, 0.10))
    usd = (tin * p[0] + tout * p[1] + cw * p[2] + cr * p[3]) / 1e6
    return {"model": model, "steps": steps, "input_tokens": tin + cw + cr, "output_tokens": tout, "usd": round(usd, 3)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("crate", type=Path)
    ap.add_argument("log_dir", type=Path)
    ap.add_argument("--configs", type=Path, default=Path("/home/user/work/oresat/oresat-configs/oresat_configs"))
    ap.add_argument("--rsysdsl", default=str(HERE.parents[2] / "target" / "debug" / "rsysdsl"))
    a = ap.parse_args()
    out = {"run": a.crate.name}
    console = (a.log_dir / "console.log").read_text() if (a.log_dir / "console.log").exists() else ""
    out["finished"] = "MODELING AGENT FINISHED" in console
    try:
        sysml = emit(a.crate)
    except subprocess.CalledProcessError as e:
        out["emit_error"] = e.stderr[-500:]
        print(json.dumps(out)); return
    cards = json.loads(subprocess.run([sys.executable, str(CARDS), str(sysml), str(a.configs)],
                                      capture_output=True, text=True, check=True).stdout)
    out["card_count_f1"] = cards["card_count_f1"]
    out["exact"] = {k: f"{v['exact']}/{v['kinds']}" for k, v in cards.items() if isinstance(v, dict)}
    out["satellite_defs"] = {k: v["satellite_def"] for k, v in cards.items() if isinstance(v, dict)}
    lint = json.loads(subprocess.run([a.rsysdsl, "lint", "--files", str(sysml)], capture_output=True, text=True).stdout)
    codes = [f.get("code") for f in lint.get("findings", [])]
    out["lint_warnings"] = lint.get("summary", {}).get("warning_count")
    out["pl_findings"] = sorted(c for c in codes if str(c).startswith("PL"))
    mx = subprocess.run([a.rsysdsl, "product-matrix", "--format", "json", "--files", str(sysml)], capture_output=True, text=True)
    if mx.returncode == 0:
        m = json.loads(mx.stdout)
        out["products"] = m.get("products")
        out["features"] = [f.get("feature") if isinstance(f, dict) else f for f in m.get("features", [])]
    src = a.crate / "src"
    out["lines"] = {f.name: len(f.read_text().splitlines()) for f in sorted(src.glob("*.rs")) if f.name != "lib.rs"}
    text = "\n".join(f.read_text() for f in src.glob("*.rs"))
    out["valued_attrs"] = len(re.findall(r"sysml::attr\([^)]*\b(default|value)\s*=", text))
    out["tbds"] = len(re.findall(r"tbd_value\s*=", text))
    out["sources"] = len(re.findall(r"/// Source:", text))
    out["module_variants"] = len(re.findall(r"sysml::module\(variant_of", text))
    out["redefines"] = len(re.findall(r"redefines\s*=", text))
    out.update(cost(a.log_dir))
    print(json.dumps(out))


if __name__ == "__main__":
    main()
