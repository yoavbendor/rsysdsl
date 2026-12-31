#!/usr/bin/env python3
"""Build the page that reviews requirements: one HTML file that works offline."""

import argparse
import base64
import json
import os
from pathlib import Path
import subprocess

EXAMPLES = {
    "robot": "warehouse_robot.msysml",
    "fixed": "warehouse_robot_corrected.msysml",
    "empty": "first_requirement.msysml",
}


def build_wasm(root: Path) -> Path:
    env = os.environ | {
        "CARGO_PROFILE_RELEASE_OPT_LEVEL": "s",
        "CARGO_PROFILE_RELEASE_LTO": "thin",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "1",
    }
    command = ["cargo", "build", "--release", "-p", "requirements-desk", "--lib"]
    command += ["--target", "wasm32-unknown-unknown", "--message-format=json-render-diagnostics"]
    lines = subprocess.check_output(command, cwd=root, env=env, text=True).splitlines()
    for message in map(json.loads, lines):
        if message.get("target", {}).get("name") == "requirements_desk":
            for file in message.get("filenames", []):
                if file.endswith(".wasm"):
                    return Path(file)
    raise SystemExit("cargo did not make the module of the page")


def page(template: str, wasm: bytes, examples: dict[str, str]) -> str:
    texts = json.dumps(examples).replace("<", "\\u003c")
    encoded = base64.b64encode(wasm).decode("ascii")
    for marker, value in [("__SAMPLES_JSON__", texts), ("__WASM_BASE64__", encoded)]:
        if template.count(marker) != 1:
            raise SystemExit(f"desk.html: expected exactly one {marker}")
        template = template.replace(marker, value)
    return template


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-o", "--output", type=Path, required=True)
    parser.add_argument("--max-kib", type=int, default=6800, help="the module may not be larger")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    here = root / "examples/requirements_desk"
    wasm = build_wasm(root).read_bytes()
    kib = len(wasm) // 1024
    if kib > args.max_kib:
        raise SystemExit(f"the module has {kib} KiB, more than {args.max_kib}")
    examples = {name: (here / file).read_text("utf-8") for name, file in EXAMPLES.items()}
    html = page((here / "desk.html").read_text("utf-8"), wasm, examples)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(html, "utf-8")
    print(f"wrote {args.output} (module: {kib} KiB)")


if __name__ == "__main__":
    main()
