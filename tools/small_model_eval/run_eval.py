#!/usr/bin/env python3
"""Minimal multi-turn evaluation harness for testing small LLMs on rsysdsl.

Zero third-party dependencies (Python 3 stdlib only). Supports:
  - Google AI Studio (Gemini / Gemma 4 models) via `GEMINI_API_KEY`
  - Local Ollama server via `--ollama-url http://127.0.0.1:11434`

Workflow per run:
  1. Scaffolds a fresh out-of-source crate via `rsysdsl new <name> --dir <tmp>`.
  2. Sends `MINI_SKILL.md` + the scaffolded `src/lib.rs` + the task spec to the model.
  3. Extracts the returned Rust code block, writes `src/lib.rs`, and runs `rsysdsl check`.
  4. Feeds concise `fix:` diagnostics back to the model for up to `--max-turns` turns.
  5. Writes a JSON summary + full transcript to `--out-dir`.

Examples:
  # Google AI Studio (free tier or $10/mo credit)
  export GEMINI_API_KEY="AIza..."
  python3 tools/small_model_eval/run_eval.py \\
      --provider gemini --model gemma-4-e4b-it \\
      --task "Model a 24V solar water pump with MPPT controller, DC pump, tank level sensor, and REQ-001 max power <= 300 W (Source: Spec §1)."

  # Local Ollama (CPU/GPU)
  python3 tools/small_model_eval/run_eval.py \\
      --provider ollama --model gemma4:e4b \\
      --task "Model a smart greenhouse with temp sensor, exhaust fan, controller, and REQ-001 max temp <= 308.15 K (Source: Spec §2)."
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
MINI_SKILL_PATH = REPO_ROOT / ".agents/skills/rsysdsl-modeling/MINI_SKILL.md"


def call_gemini(model: str, api_key: str, messages: list[dict[str, str]]) -> str:
    url = (
        f"https://generativelanguage.googleapis.com/v1beta/models/"
        f"{model}:generateContent?key={api_key}"
    )
    contents = []
    for m in messages:
        role = "user" if m["role"] == "user" else "model"
        contents.append({"role": role, "parts": [{"text": m["content"]}]})
    payload = {
        "contents": contents,
        "generationConfig": {"temperature": 0.0, "maxOutputTokens": 4096},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Gemini API HTTP {exc.code}: {body}") from exc

    candidates = data.get("candidates") or []
    if not candidates:
        raise RuntimeError(f"Gemini API returned no candidates: {data}")
    parts = candidates[0].get("content", {}).get("parts", [])
    return "".join(p.get("text", "") for p in parts)


def call_ollama(model: str, ollama_url: str, messages: list[dict[str, str]]) -> str:
    url = f"{ollama_url.rstrip('/')}/api/chat"
    payload = {
        "model": model,
        "messages": messages,
        "stream": False,
        "think": False,
        "options": {"temperature": 0.0, "num_ctx": 8192, "num_predict": 2500},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=600) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return data.get("message", {}).get("content", "")


def extract_rust_code(text: str) -> str | None:
    blocks = re.findall(r"```(?:rust|rs)?\s*\n(.*?)```", text, flags=re.DOTALL)
    if blocks:
        # Prefer the largest code block (full src/lib.rs).
        return max(blocks, key=len).strip() + "\n"
    if "#[sysml::package" in text:
        return text.strip() + "\n"
    return None


def find_rsysdsl_bin() -> str:
    for candidate in (
        REPO_ROOT / "target/release/rsysdsl",
        REPO_ROOT / "target/debug/rsysdsl",
    ):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    which = shutil.which("rsysdsl")
    if which:
        return which
    raise RuntimeError(
        "rsysdsl binary not found; build it first with `cargo build -p sysml-cli`"
    )


def main() -> int:
    ap = argparse.ArgumentParser(description="Small-model rsysdsl eval loop")
    ap.add_argument("--provider", choices=["gemini", "ollama"], required=True)
    ap.add_argument("--model", required=True, help="e.g. gemma-4-e4b-it or gemma4:e4b")
    ap.add_argument("--task", required=True, help="System modeling prompt")
    ap.add_argument("--name", default="eval_system", help="Crate/model name")
    ap.add_argument("--max-turns", type=int, default=6)
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--out-dir", type=Path, default=None)
    args = ap.parse_args()

    api_key = os.environ.get("GEMINI_API_KEY", "")
    if args.provider == "gemini" and not api_key:
        print("error: set GEMINI_API_KEY environment variable", file=sys.stderr)
        return 2

    rsysdsl_bin = find_rsysdsl_bin()
    mini_skill = MINI_SKILL_PATH.read_text(encoding="utf-8")

    work_dir = Path(tempfile.mkdtemp(prefix="rsysdsl_eval_"))
    crate_dir = work_dir / args.name
    try:
        scaffold = subprocess.run(
            [rsysdsl_bin, "new", args.name, "--dir", str(crate_dir)],
            capture_output=True,
            text=True,
            check=False,
        )
        if scaffold.returncode != 0:
            print(f"error: scaffold failed: {scaffold.stderr}", file=sys.stderr)
            return 2

        # Reuse workspace Cargo.lock so offline/fast resolution works.
        lock = REPO_ROOT / "Cargo.lock"
        if lock.is_file():
            shutil.copy2(lock, crate_dir / "Cargo.lock")

        lib_path = crate_dir / "src/lib.rs"
        initial_lib = lib_path.read_text(encoding="utf-8")

        system_prompt = (
            f"{mini_skill}\n\n"
            f"TASK:\n{args.task}\n\n"
            "Return the COMPLETE updated `src/lib.rs` inside a single ```rust ... ``` code block. "
            "Preserve `pub fn build_model() -> Model` and `#[cfg(test)] mod tests`."
        )
        messages = [
            {
                "role": "user",
                "content": f"{system_prompt}\n\nCURRENT `src/lib.rs`:\n```rust\n{initial_lib}\n```",
            }
        ]

        transcript = []
        passed = False
        t0 = time.monotonic()

        for turn in range(1, args.max_turns + 1):
            print(f"[turn {turn}/{args.max_turns}] calling {args.provider}:{args.model}...", file=sys.stderr)
            if args.provider == "gemini":
                reply = call_gemini(args.model, api_key, messages)
            else:
                reply = call_ollama(args.model, args.ollama_url, messages)

            messages.append({"role": "assistant", "content": reply})
            code = extract_rust_code(reply)
            if not code:
                feedback = "No ```rust code block found. Return the COMPLETE `src/lib.rs` in one ```rust block."
                transcript.append({"turn": turn, "status": "no_code", "feedback": feedback})
                messages.append({"role": "user", "content": feedback})
                continue

            lib_path.write_text(code, encoding="utf-8")
            chk = subprocess.run(
                [rsysdsl_bin, "check", str(crate_dir), "--format", "markdown"],
                capture_output=True,
                text=True,
                check=False,
            )
            transcript.append(
                {
                    "turn": turn,
                    "exit_code": chk.returncode,
                    "check_output": chk.stdout + chk.stderr,
                }
            )
            if chk.returncode == 0:
                passed = True
                print(f"[turn {turn}] PASS!", file=sys.stderr)
                break

            feedback = (
                "`rsysdsl check` failed with the following diagnostics. "
                "Fix every `fix:` item and return the COMPLETE updated `src/lib.rs` in one ```rust block:\n\n"
                f"{chk.stdout}\n{chk.stderr}"
            )
            print(f"[turn {turn}] check failed (exit {chk.returncode}), feeding fixes back...", file=sys.stderr)
            messages.append({"role": "user", "content": feedback})

        summary = {
            "provider": args.provider,
            "model": args.model,
            "task": args.task,
            "passed": passed,
            "turns_used": len(transcript),
            "max_turns": args.max_turns,
            "elapsed_s": round(time.monotonic() - t0, 2),
            "crate_dir": str(crate_dir),
        }
        print(json.dumps(summary, indent=2))
        if args.out_dir:
            args.out_dir.mkdir(parents=True, exist_ok=True)
            (args.out_dir / "summary.json").write_text(json.dumps(summary, indent=2))
            (args.out_dir / "transcript.json").write_text(json.dumps(transcript, indent=2))
            shutil.copy2(lib_path, args.out_dir / "final_lib.rs")
        return 0 if passed else 1
    finally:
        if not args.out_dir:
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
