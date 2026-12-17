#!/usr/bin/env python3
"""Build the public network simulator as a single offline HTML file."""

import argparse
import base64
import json
from pathlib import Path
import subprocess


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    build = subprocess.check_output([
        "cargo", "build", "--locked", "--release", "-p", "sysml-net",
        "--example", "network_wasm", "--target", "wasm32-unknown-unknown",
        "--message-format=json-render-diagnostics",
    ], cwd=root, text=True)
    wasm_paths = [
        Path(filename)
        for line in build.splitlines()
        for message in [json.loads(line)]
        if message.get("reason") == "compiler-artifact"
        and message["target"]["name"] == "network_wasm"
        for filename in message["filenames"]
        if filename.endswith(".wasm")
    ]
    if len(wasm_paths) != 1:
        raise SystemExit("Cargo did not produce the expected network_wasm module")
    template = (root / "examples/network_browser/index.html").read_text(encoding="utf-8")
    wasm = base64.b64encode(wasm_paths[0].read_bytes()).decode("ascii")
    args.output.write_text(template.replace("__NETWORK_WASM_BASE64__", wasm), encoding="utf-8")
    print(args.output.resolve())


if __name__ == "__main__":
    main()
