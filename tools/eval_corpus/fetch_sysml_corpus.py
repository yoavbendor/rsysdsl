#!/usr/bin/env python3
"""Fetch the 10 commit-pinned public SysML v2 models into /tmp/sysml_eval_corpus.

Uses `gh api` (preferred when GitHub CLI is authenticated) with fallback to
`raw.githubusercontent.com` via urllib. Never vendors third-party models into git.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import shutil
import subprocess
import sys
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_MANIFEST = Path(__file__).resolve().parent / "manifest.json"
DEFAULT_OUT_DIR = Path("/tmp/sysml_eval_corpus")


def fetch_bytes(repo: str, commit: str, path: str) -> bytes:
    quoted_path = urllib.parse.quote(path, safe="/")
    if shutil.which("gh"):
        endpoint = f"repos/{repo}/contents/{quoted_path}?ref={commit}"
        proc = subprocess.run(
            ["gh", "api", endpoint, "--jq", ".content"],
            capture_output=True,
            text=True,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            return base64.b64decode(proc.stdout.strip())
    url = f"https://raw.githubusercontent.com/{repo}/{commit}/{quoted_path}"
    with urllib.request.urlopen(url, timeout=30) as resp:
        return resp.read()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR)
    parser.add_argument("--force", action="store_true", help="Re-download even if cached")
    args = parser.parse_args()

    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    args.out_dir.mkdir(parents=True, exist_ok=True)

    results = []
    failures = 0
    for entry in manifest["models"]:
        model_id = entry["id"]
        dest = args.out_dir / f"{model_id}.sysml"
        if dest.exists() and dest.stat().st_size > 0 and not args.force:
            data = dest.read_bytes()
            status = "cached"
        else:
            try:
                data = fetch_bytes(entry["repo"], entry["commit"], entry["path"])
                if not data.strip():
                    raise ValueError("empty response")
                dest.write_bytes(data)
                status = "fetched"
            except Exception as exc:
                print(f"FAIL {model_id}: {exc}", file=sys.stderr)
                failures += 1
                continue

        sha256 = hashlib.sha256(data).hexdigest()[:12]
        lines = data.count(b"\n") + 1
        results.append(
            {
                "id": model_id,
                "path": str(dest),
                "bytes": len(data),
                "lines": lines,
                "sha256": sha256,
                "license": entry["license"],
                "status": status,
            }
        )
        print(f"OK   {model_id:24s} {status:7s} {lines:4d} lines  {len(data):6d} B  sha256={sha256}")

    index_path = args.out_dir / "index.json"
    index_path.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(f"\nFetched {len(results)}/{len(manifest['models'])} models into {args.out_dir}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
