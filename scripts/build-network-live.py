#!/usr/bin/env python3
"""Build one offline HTML page that simulates a network model live in the browser.

The model is a Rust file with one `pub fn <name>() -> Network` (as `rsysdsl net-import`
writes it), or SysML files, which are imported to Rust first. The model and the simulator are
compiled to WebAssembly together; the page runs them in a worker and draws the net-view
viewer bucket by bucket, read from the model's live instances.
"""

import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def import_sysml(root: Path, files: list[Path], out: Path) -> None:
    subprocess.check_call(
        ["cargo", "run", "-q", "-p", "sysml-cli", "--", "net-import",
         *[str(f) for f in files], "-o", str(out)],
        cwd=root,
    )


# What the page uses once, to read and write models: small rather than fast.
SMALL = ["sysml-ir", "sysml-emit", "serde_json", "serde_core"]


def build_wasm(root: Path, model_rs: Path | None = None, *, model_list: Path | None = None) -> Path:
    env = os.environ.copy()
    env.pop("RSYSDSL_LIVE_MODEL", None)
    env.pop("RSYSDSL_LIVE_MODELS", None)
    # Each crate compiled in one piece: a tenth smaller.
    env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = "1"
    if model_list is not None:
        env["RSYSDSL_LIVE_MODELS"] = str(model_list.resolve())
    elif model_rs is not None:
        env["RSYSDSL_LIVE_MODEL"] = str(model_rs.resolve())
    small = [f'--config=profile.release.package.{name}.opt-level="s"' for name in SMALL]
    build = subprocess.check_output([
        "cargo", "build", "--release", "-p", "network-live", "--lib",
        "--target", "wasm32-unknown-unknown", "--message-format=json-render-diagnostics", *small,
    ], cwd=root, env=env, text=True)
    wasm = [
        Path(f)
        for line in build.splitlines()
        for m in [json.loads(line)]
        if m.get("reason") == "compiler-artifact" and m["target"]["name"] == "network_live"
        for f in m["filenames"]
        if f.endswith(".wasm")
    ]
    if len(wasm) != 1:
        raise SystemExit("cargo did not produce the network_live module")
    return wasm[0]


def model_name(model_rs: Path) -> str:
    """What the model selector shows: the name of the one model function (plain, or in
    `network!`), or of its file when the function is just called `model`."""
    names = re.findall(r"^\s*pub fn (\w+)\(\) -> Network", model_rs.read_text(encoding="utf-8"), re.M)
    if len(names) != 1:
        raise SystemExit(f"{model_rs}: expected one `pub fn <name>() -> Network`, found {len(names)}")
    return model_rs.stem if names[0] == "model" else names[0]


def page(root: Path, wasm: Path, buckets: int, models: list[str], rolling: bool) -> str:
    template = (root / "crates/sysml-net/src/view.html").read_text(encoding="utf-8")
    live = (root / "examples/network_live/live.js").read_text(encoding="utf-8")
    controls = (root / "examples/network_live/controls.js").read_text(encoding="utf-8")
    controls = controls.replace("__MODELS__", json.dumps(models))
    live = (live.replace("__NETWORK_LIVE_WASM_BASE64__", base64.b64encode(wasm.read_bytes()).decode("ascii"))
                .replace("__BUCKETS__", str(buckets)))
    for marker in ("/*TITLE*/", "/*BUNDLE*/", "/*LIVE*/"):
        if template.count(marker) != 1:
            raise SystemExit(f"view.html: expected one {marker}")
    # live.js reads these: what the page offers.
    flags = " data-scenario-editor" + (' data-run-mode="rolling" data-multicast-load' if rolling else "")
    if template.count('<html lang="en">') != 1:
        raise SystemExit("view.html: expected one <html> tag")
    template = template.replace('<html lang="en">', f'<html lang="en"{flags}>')
    return (template.replace("/*TITLE*/", "rsysdsl live simulation")
                    .replace("/*BUNDLE*/", "null")
                    .replace("/*LIVE*/", controls + live))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("model", nargs="+", type=Path, help="model .rs files (more than one: the page offers a choice), or the .sysml files of one model")
    parser.add_argument("-o", "--output", type=Path, required=True, help="the HTML page to write")
    parser.add_argument("--buckets", type=int, default=600, help="time buckets the run is drawn in")
    parser.add_argument("--max-kib", type=int, help="fail when the WebAssembly module is larger than this")
    parser.add_argument("--rolling", action="store_true",
                        help="run on in real time until stopped, with adjustable multicast load; "
                             "the page keeps the last --buckets buckets of 50 ms")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    models = [m.resolve() for m in args.model]
    with tempfile.TemporaryDirectory() as tmp:
        if all(m.suffix == ".rs" for m in models):
            sources = models
        elif all(m.suffix == ".sysml" for m in models):
            sources = [Path(tmp) / "model.rs"]
            import_sysml(root, models, sources[0])
        else:
            sys.exit("give .rs models or .sysml files, not both")
        names = [model_name(m) for m in sources]
        model_list = Path(tmp) / "models.txt"
        model_list.write_text("".join(f"{m}\n" for m in sources), encoding="utf-8")
        wasm = build_wasm(root, model_list=model_list)
    args.output.write_text(page(root, wasm, args.buckets, names, args.rolling), encoding="utf-8")
    kib = wasm.stat().st_size // 1024
    print(f"wrote {args.output.resolve()} ({kib} KiB module)")
    if args.max_kib and kib > args.max_kib:
        raise SystemExit(f"error: the module has {kib} KiB, more than the budget of {args.max_kib}")


if __name__ == "__main__":
    main()
