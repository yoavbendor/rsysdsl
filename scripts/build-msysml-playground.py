#!/usr/bin/env python3
"""Build the offline two-panel `.msysml` learning playground HTML page (client-side WASM)."""

import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess


def build_wasm(root: Path) -> Path:
    env = os.environ.copy()
    env["CARGO_PROFILE_RELEASE_OPT_LEVEL"] = "z"
    env["CARGO_PROFILE_RELEASE_LTO"] = "thin"
    env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = "1"
    build = subprocess.check_output(
        [
            "cargo",
            "build",
            "--release",
            "-p",
            "msysml-playground",
            "--lib",
            "--target",
            "wasm32-unknown-unknown",
            "--message-format=json-render-diagnostics",
        ],
        cwd=root,
        env=env,
        text=True,
    )
    wasm = [
        Path(f)
        for line in build.splitlines()
        for m in [json.loads(line)]
        if m.get("reason") == "compiler-artifact" and m["target"]["name"] == "msysml_playground"
        for f in m["filenames"]
        if f.endswith(".wasm")
    ]
    if len(wasm) != 1:
        raise SystemExit("cargo did not produce the msysml_playground module")
    return wasm[0]


def viewer_scripts(root: Path) -> str:
    """The scripts of the diagram's page, those and in the order that `viewer.rs` has them, and our own."""
    source = root / "crates/sysml-view/src/viewer.rs"
    files = re.findall(r'include_str!\(\s*"([^"]+\.js)"\s*\)', source.read_text(encoding="utf-8"))
    if len(files) != 7:
        raise SystemExit(f"{source}: expected the 7 scripts of the viewer, found {files}")
    paths = [source.parent / f for f in files] + [root / "examples/msysml_playground/viewer_bridge.js"]
    texts = [re.sub("</(script)", r"<\\/\1", p.read_text(encoding="utf-8"), flags=re.I) for p in paths]
    return "".join(f"<script>{text}</script>\n" for text in texts)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-o", "--output", type=Path, required=True, help="output HTML path")
    parser.add_argument("--max-kib", type=int, default=8300, help="maximum WASM size in KiB")
    args = parser.parse_args()

    root = Path(__file__).resolve().parents[1]
    wasm = build_wasm(root)
    kib = wasm.stat().st_size // 1024
    template = (root / "examples/msysml_playground/playground.html").read_text(encoding="utf-8")
    marker = "__MSYSML_PLAYGROUND_WASM_BASE64__"
    if template.count(marker) != 1:
        raise SystemExit(f"playground.html: expected exactly one {marker}")
    sdv_marker = "__SDV_MSYSML_JSON__"
    if template.count(sdv_marker) != 1:
        raise SystemExit(f"playground.html: expected exactly one {sdv_marker}")
    ebike_marker = "__EBIKE_LESSONS_JSON__"
    if template.count(ebike_marker) != 1:
        raise SystemExit(f"playground.html: expected exactly one {ebike_marker}")
    scripts_marker = "__VIEWER_SCRIPTS_JSON__"
    if template.count(scripts_marker) != 1:
        raise SystemExit(f"playground.html: expected exactly one {scripts_marker}")
    sdv_src = (root / "examples/sdv/sdv.msysml").read_text(encoding="utf-8")
    ebike_files = [
        "01_parts.msysml",
        "02_ports.msysml",
        "03_requirements.msysml",
        "04_functions.msysml",
        "05_states_physics.msysml",
        "06_trade_study.msysml",
        "07_change_impact.msysml",
    ]
    ebike_srcs = {
        name: (root / "examples/ebike" / name).read_text(encoding="utf-8")
        for name in ebike_files
    }
    encoded = base64.b64encode(wasm.read_bytes()).decode("ascii")
    out_html = (
        template.replace(marker, encoded)
        .replace(scripts_marker, json.dumps(viewer_scripts(root)).replace("<", "\\u003c"))
        .replace(sdv_marker, json.dumps(sdv_src))
        .replace(ebike_marker, json.dumps(ebike_srcs))
    )
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(out_html, encoding="utf-8")
    print(f"wrote {args.output.resolve()} ({kib} KiB module)")
    if args.max_kib and kib > args.max_kib:
        raise SystemExit(f"error: module is {kib} KiB, exceeds limit of {args.max_kib} KiB")


if __name__ == "__main__":
    main()
