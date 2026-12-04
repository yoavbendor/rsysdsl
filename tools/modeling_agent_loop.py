#!/usr/bin/env python3
"""Closed-loop Big-Brain (`Haiku` / `GPT-6-Luna` / `Gemini`) <-> `docmem` <-> `rsysdsl` modeling agent.

Zero external Python dependencies (Python 3.10+ standard library only).

Workflow encoded:
  1. Scaffolds `--crate-dir` via `rsysdsl new` if needed and always preserves the full
     `src/lib.rs` contract (`use sysml_dsl::prelude::*;`, 4-layer packages, `build_model()`,
     `audit_model_with_stdlib`, `lint_model`).
  2. Equips the modeling agent with `run_docmem` (`find --scope`, `outline`, multi-handle
     `read`, `trace`, `note`, `next-fact`), `write_and_test_model` (`cargo test`), and `finish`.
  3. Runs unified full-verbosity traces (`DOCMEM_TRACE=3`, `RSYSDSL_TRACE=3`,
     `tools/trace_watch.py`, and `agent_trace.jsonl`) in `--log-dir`.
  4. Supports corporate OpenAI-compatible gateways (`DOCMEM_API_BASE`, `DOCMEM_AUTH=token-cmd`,
     `DOCMEM_TOKEN_CMD`, `DOCMEM_CA_BUNDLE`), native Anthropic API (`--provider anthropic` +
     `ANTHROPIC_API_KEY`), Google AI Studio (`GEMINI_API_KEY`), and local Ollama.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import ssl
import subprocess
import sys
import time
import urllib.error
import urllib.request

RSYSDSL_ROOT = Path(__file__).resolve().parent.parent

DEFAULT_MINI_SKILL = """\
# docmem Mini-Skill
1. Find (zero URI reads, returns short handles H1, H2, ...):
   docmem find --db "<KB>" --scope "<SCOPE>" "<query>"
2. Outline (zero URI reads, document table of contents with per-section handles):
   docmem outline --db "<KB>" H1
3. Read (verified read-back; check [status: ok]; supports multiple handles at once):
   docmem read --db "<KB>" H1 H2
4. Trace (zero URI reads, follow links/IDs/ontology concepts):
   docmem trace --db "<KB>" H1
5. Next-Fact (stream verified modeling facts from scope):
   docmem next-fact --db "<KB>" --scope "<SCOPE>" --batch 3
Rules: Never cite a handle without reading [status: ok]. Never guess flags or long URIs.
"""


def _find_docmem_bin(explicit: str | None) -> str:
    if explicit:
        return explicit
    if os.environ.get("DOCMEM_BIN"):
        return os.environ["DOCMEM_BIN"]
    sibling = RSYSDSL_ROOT.parent / "docmem" / ".venv" / "bin" / "docmem"
    if sibling.exists():
        return str(sibling)
    return shutil.which("docmem") or "docmem"


def _load_mini_skill() -> str:
    sibling = RSYSDSL_ROOT.parent / "docmem" / "MINI_SKILL.md"
    if sibling.exists():
        return sibling.read_text(encoding="utf-8")
    return DEFAULT_MINI_SKILL


def _ssl_context() -> ssl.SSLContext | None:
    ca = os.environ.get("DOCMEM_CA_BUNDLE")
    if not ca:
        return None
    if not os.path.isfile(ca):
        raise SystemExit(f"modeling_agent_loop: DOCMEM_CA_BUNDLE={ca} is not a file")
    return ssl.create_default_context(cafile=ca)


def _resolve_bearer_token(explicit_key: str | None) -> str:
    if os.environ.get("DOCMEM_AUTH") == "token-cmd":
        cmd = os.environ.get("DOCMEM_TOKEN_CMD")
        if not cmd:
            raise SystemExit("modeling_agent_loop: DOCMEM_AUTH=token-cmd requires DOCMEM_TOKEN_CMD")
        tok = subprocess.check_output(shlex.split(cmd), text=True).strip()
        if not tok:
            raise SystemExit("modeling_agent_loop: DOCMEM_TOKEN_CMD returned an empty token")
        return tok
    return explicit_key or os.environ.get("DOCMEM_API_KEY") or os.environ.get("GEMINI_API_KEY") or "none"


def _http_post_json(url: str, headers: dict[str, str], body: dict, *, retries: int = 4) -> dict:
    ctx = _ssl_context()
    payload = json.dumps(body).encode("utf-8")
    for attempt in range(retries):
        req = urllib.request.Request(url, data=payload, headers=headers, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=300, context=ctx) as resp:
                return json.load(resp)
        except urllib.error.HTTPError as exc:
            err_body = exc.read().decode("utf-8", "replace")[:400]
            if exc.code in (429, 503, 529) and attempt + 1 < retries:
                wait = 5 * (attempt + 1)
                print(f"  [retry] HTTP {exc.code}; sleeping {wait}s...", flush=True)
                time.sleep(wait)
                continue
            raise SystemExit(f"modeling_agent_loop: HTTP {exc.code} from {url}: {err_body}") from None
    raise SystemExit(f"modeling_agent_loop: exhausted retries calling {url}")


def _build_system_prompt(kb: Path, scope: str, goal: str, exclude_note: str) -> str:
    mini_skill = _load_mini_skill()
    excl = f"\n- **Hard exclusion:** {exclude_note} (never mention excluded variants, even in comments)." if exclude_note else ""
    return (
        "You are an expert Rust + SysML v2 systems engineer authoring an `rsysdsl` model crate.\n"
        f"You have `run_docmem` to query the knowledge base at `{kb}` (scope: `{scope}`).\n"
        "Follow `MINI_SKILL.md` strictly:\n\n"
        f"{mini_skill}\n\n"
        "### Modeling Rules (MUST follow)\n"
        f"- **Always pass `--db {kb}`** to `run_docmem`, and **`--scope {scope}`** on every `find` call.\n"
        "- **Verify before modeling:** never cite or model a fact you have not read with `[status: ok]` "
        "(via `read H1 H2 ...` or `next-fact --scope`).\n"
        "- **Preserve the scaffold contract:** keep `use sysml_dsl::prelude::*;`, the exact 4 package names, "
        "`pub fn build_model() -> Model`, and `#[cfg(test)] mod tests` (`audit_model_with_stdlib` + `lint_model`) "
        "from the scaffolded `src/lib.rs`.\n"
        "- **Units & counts:** SI units only (`m`, `m/s`, `W`, `s`, `kg`, `Pa`, `N`, `V`, `A`, `Hz`) on `Quantity<f64>` "
        "(convert non-SI units like `kn`, `lb`, `ft`, `PS`, `nmi` to SI and note the original in `///` doc comments). "
        "Dimensionless counts use `#[sysml::attr(default = ..., dimensionless)]` on `f64` with names ending in `_count`.\n"
        "- **No invented numbers:** if a requirement has no numeric threshold in the source, use `tbd_value = \"...\"`.\n"
        "- **Interfaces & reuse:** with 3+ interfaces, declare an `#[sysml::interface(abstract)]` parent and "
        "`#[sysml::specializes(...)]`. Share common subsystems across variants; do NOT duplicate identical port sets "
        "across sibling concrete parts.\n"
        "- **Provenance:** add `/// Provenance: <doc> › <section>` on every part and `#[sysml::rationale(\"Source: ...\")]` "
        "on every requirement."
        f"{excl}\n\n"
        f"### Mission Goal\n{goal}\n\n"
        "Loop: research with `run_docmem` -> write & verify with `write_and_test_model` until `cargo test` returns `rc=0` "
        "(0 compiler errors, 0 Open-MBEE audit warnings, 0 lint findings) -> call `finish`."
    )


TOOLS_OPENAI = [
    {
        "type": "function",
        "function": {
            "name": "run_docmem",
            "description": (
                "Run a `docmem` CLI subcommand (e.g. ['find', '--db', '<KB>', '--scope', '<SCOPE>', 'query'], "
                "['outline', '--db', '<KB>', 'H1'], ['read', '--db', '<KB>', 'H1', 'H2'], "
                "['trace', '--db', '<KB>', 'H1'], ['next-fact', '--db', '<KB>', '--scope', '<SCOPE>', '--batch', '3'])."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "args": {"type": "array", "items": {"type": "string"}, "description": "Arguments after `docmem`."}
                },
                "required": ["args"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "write_and_test_model",
            "description": "Write the complete updated `src/lib.rs` and run `cargo test` (rustc + OMG stdlib audit + strict lint).",
            "parameters": {
                "type": "object",
                "properties": {
                    "rust_code": {"type": "string", "description": "Complete Rust source code for `src/lib.rs`."}
                },
                "required": ["rust_code"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "finish",
            "description": "Call once `cargo test` passes (`rc=0`) to finalize the modeling session.",
            "parameters": {
                "type": "object",
                "properties": {"summary": {"type": "string"}},
                "required": ["summary"],
            },
        },
    },
]

TOOLS_ANTHROPIC = [
    {
        "name": t["function"]["name"],
        "description": t["function"]["description"],
        "input_schema": t["function"]["parameters"],
    }
    for t in TOOLS_OPENAI
]


def _extract_rust(raw: str) -> str:
    m = re.search(r"```rust\s*\n(.*?)```", raw, re.S) or re.search(r"```\s*\n(.*?)```", raw, re.S)
    if m:
        return m.group(1).strip() + "\n"
    txt = re.sub(r"^```(?:rust)?\s*\n", "", raw.strip())
    txt = re.sub(r"\n```\s*$", "", txt)
    return txt.strip() + "\n"


def _run_openai_loop(args, system_prompt: str, user_prompt: str, exec_tool, log_ev) -> None:
    api_base = args.api_base or os.environ.get("DOCMEM_API_BASE")
    if not api_base and os.environ.get("GEMINI_API_KEY"):
        api_base = "https://generativelanguage.googleapis.com/v1beta/openai/"
    if not api_base:
        raise SystemExit("modeling_agent_loop: set --api-base or DOCMEM_API_BASE (or use --provider anthropic)")
    url = api_base.rstrip("/") + "/chat/completions"

    messages: list[dict] = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_prompt},
    ]

    for step in range(1, args.max_steps + 1):
        print(f"[agent] Step {step}/{args.max_steps}: calling {args.model}...", flush=True)
        headers = {
            "Authorization": f"Bearer {_resolve_bearer_token(args.api_key)}",
            "Content-Type": "application/json",
        }
        body: dict = {
            "model": args.model,
            "temperature": 0,
            "max_tokens": args.max_tokens,
            "tools": TOOLS_OPENAI,
            "messages": messages,
        }
        if args.reasoning_effort:
            body["reasoning_effort"] = args.reasoning_effort

        t0 = time.perf_counter()
        data = _http_post_json(url, headers, body)
        dt = round(time.perf_counter() - t0, 2)

        msg = (data.get("choices") or [{}])[0].get("message") or {}
        tool_calls = msg.get("tool_calls") or []
        usage = data.get("usage") or {}
        names = [tc.get("function", {}).get("name", "") for tc in tool_calls]
        print(f"[agent] Step {step}: {dt}s | usage={usage} | tools={names}", flush=True)
        log_ev({"step": step, "provider": "openai", "model": args.model, "llm_seconds": dt, "usage": usage, "tools": names})

        # Preserve raw assistant message dict (keeps Gemini thought_signature on tool_calls)
        messages.append(msg)
        if not tool_calls:
            print("[agent] Model returned text without tool calls; stopping.", flush=True)
            break

        for tc in tool_calls:
            fn = tc.get("function", {}).get("name", "")
            raw_args = tc.get("function", {}).get("arguments") or "{}"
            fn_args = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
            done, result = exec_tool(fn, fn_args)
            if done:
                return
            messages.append({"role": "tool", "tool_call_id": tc["id"], "content": result})


def _run_anthropic_loop(args, system_prompt: str, user_prompt: str, exec_tool, log_ev) -> None:
    api_key = args.api_key or os.environ.get("ANTHROPIC_API_KEY")
    if not api_key:
        raise SystemExit("modeling_agent_loop: --provider anthropic requires ANTHROPIC_API_KEY or --api-key")
    base = (args.api_base or os.environ.get("ANTHROPIC_BASE_URL") or "https://api.anthropic.com").rstrip("/")
    url = f"{base}/v1/messages"
    messages: list[dict] = [{"role": "user", "content": user_prompt}]

    for step in range(1, args.max_steps + 1):
        print(f"[agent] Step {step}/{args.max_steps}: calling Anthropic {args.model}...", flush=True)
        headers = {
            "x-api-key": api_key,
            "anthropic-version": "2023-06-01",
            "content-type": "application/json",
        }
        body = {
            "model": args.model,
            "max_tokens": args.max_tokens,
            "temperature": 0,
            "system": system_prompt,
            "tools": TOOLS_ANTHROPIC,
            "messages": messages,
        }
        t0 = time.perf_counter()
        data = _http_post_json(url, headers, body)
        dt = round(time.perf_counter() - t0, 2)

        blocks = data.get("content") or []
        tool_uses = [b for b in blocks if b.get("type") == "tool_use"]
        usage = data.get("usage") or {}
        names = [b["name"] for b in tool_uses]
        print(f"[agent] Step {step}: {dt}s | usage={usage} | tools={names}", flush=True)
        log_ev({"step": step, "provider": "anthropic", "model": args.model, "llm_seconds": dt, "usage": usage, "tools": names})

        messages.append({"role": "assistant", "content": blocks})
        if not tool_uses:
            print("[agent] Model returned text without tool calls; stopping.", flush=True)
            break

        tool_results = []
        for b in tool_uses:
            done, result = exec_tool(b["name"], b.get("input") or {})
            if done:
                return
            tool_results.append({"type": "tool_result", "tool_use_id": b["id"], "content": result})
        messages.append({"role": "user", "content": tool_results})


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description="Closed-loop docmem <-> rsysdsl modeling agent with unified full tracing.")
    ap.add_argument("--kb", type=Path, required=True, help="path to docmem KB directory")
    ap.add_argument("--scope", required=True, help="named docmem scope (`docmem scope save`)")
    ap.add_argument("--crate-dir", type=Path, required=True, help="target rsysdsl crate directory (scaffolded if absent)")
    ap.add_argument("--crate-name", required=True, help="snake_case crate name for `rsysdsl new`")
    ap.add_argument("--docmem-bin", default=None, help="path to docmem CLI (auto-detected if omitted)")
    ap.add_argument("--goal", required=True, help="modeling goal statement")
    ap.add_argument("--exclude-note", default="", help="optional hard exclusion instruction (e.g. 'Exclude Type IX')")
    ap.add_argument("--seed-facts", type=Path, default=None, help="optional JSON file of pre-mined verified facts")
    ap.add_argument("--log-dir", type=Path, required=True, help="directory for docmem_trace.jsonl, rsysdsl_trace.jsonl, agent_trace.jsonl")
    ap.add_argument("--provider", choices=("openai", "anthropic"), default="openai", help="openai (corporate gateway / Gemini / Ollama) or anthropic (native Claude API)")
    ap.add_argument("--api-base", default=None, help="API base URL (defaults to DOCMEM_API_BASE or Gemini/Anthropic default)")
    ap.add_argument("--api-key", default=None, help="API key (defaults to DOCMEM_API_KEY / GEMINI_API_KEY / ANTHROPIC_API_KEY)")
    ap.add_argument("--model", required=True, help="model ID (e.g. claude-haiku-4-5, gpt-6-luna, gemini-flash-latest)")
    ap.add_argument("--reasoning-effort", default=None, help="optional reasoning_effort (e.g. low, none)")
    ap.add_argument("--max-tokens", type=int, default=32768)
    ap.add_argument("--max-steps", type=int, default=12)
    ap.add_argument("--dry-run", action="store_true", help="print resolved config and system prompt, then exit")
    a = ap.parse_args(argv)

    a.log_dir.mkdir(parents=True, exist_ok=True)
    docmem_trace = a.log_dir / "docmem_trace.jsonl"
    rsysdsl_trace = a.log_dir / "rsysdsl_trace.jsonl"
    agent_trace = a.log_dir / "agent_trace.jsonl"
    docmem_bin = _find_docmem_bin(a.docmem_bin)

    system_prompt = _build_system_prompt(a.kb, a.scope, a.goal, a.exclude_note)
    if a.dry_run:
        print(json.dumps({
            "rsysdsl_root": str(RSYSDSL_ROOT),
            "docmem_bin": docmem_bin,
            "provider": a.provider,
            "model": a.model,
            "kb": str(a.kb),
            "scope": a.scope,
            "crate_dir": str(a.crate_dir),
            "log_dir": str(a.log_dir),
        }, indent=2))
        print("\n--- SYSTEM PROMPT ---\n" + system_prompt[:1500])
        return

    # 1. Scaffold crate via `rsysdsl new` if absent
    rsys_env = dict(os.environ)
    rsys_env["RSYSDSL_TRACE"] = "3"
    rsys_env["RSYSDSL_TRACE_LOG"] = str(rsysdsl_trace)
    if not (a.crate_dir / "Cargo.toml").exists():
        print(f"[setup] Scaffolding {a.crate_name} at {a.crate_dir}...", flush=True)
        subprocess.run(
            ["cargo", "run", "-q", "--bin", "rsysdsl", "--", "new", "--dir", str(a.crate_dir), a.crate_name],
            cwd=str(RSYSDSL_ROOT), env=rsys_env, check=True,
        )

    # 2. Start `tools/trace_watch.py` on <crate_dir>/src
    watcher = None
    watch_script = RSYSDSL_ROOT / "tools" / "trace_watch.py"
    if watch_script.exists():
        watcher = subprocess.Popen(
            [sys.executable, str(watch_script), "--log", str(rsysdsl_trace), "--level", "3", str(a.crate_dir / "src")],
            cwd=str(RSYSDSL_ROOT), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

    lib_rs = a.crate_dir / "src" / "lib.rs"

    def log_ev(ev: dict) -> None:
        with agent_trace.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(ev, ensure_ascii=False) + "\n")

    def exec_tool(name: str, fn_args: dict) -> tuple[bool, str]:
        if name == "run_docmem":
            env = dict(os.environ)
            env["DOCMEM_TRACE"] = "3"
            env["DOCMEM_TRACE_LOG"] = str(docmem_trace)
            cmd = [docmem_bin] + [str(x) for x in (fn_args.get("args") or [])]
            t0 = time.perf_counter()
            proc = subprocess.run(cmd, env=env, text=True, capture_output=True, timeout=120)
            dt = round(time.perf_counter() - t0, 2)
            out = (proc.stdout or "") + ("\nSTDERR:\n" + proc.stderr if proc.stderr else "")
            log_ev({"tool": "run_docmem", "args": fn_args.get("args"), "rc": proc.returncode, "seconds": dt, "out_chars": len(out)})
            print(f"  [docmem] {' '.join(cmd[1:])} -> rc={proc.returncode} ({dt}s)", flush=True)
            return False, out[:8000]

        if name == "write_and_test_model":
            code = _extract_rust(fn_args.get("rust_code", ""))
            lib_rs.write_text(code, encoding="utf-8")
            t0 = time.perf_counter()
            proc = subprocess.run(
                ["cargo", "test", "--manifest-path", str(a.crate_dir / "Cargo.toml")],
                cwd=str(RSYSDSL_ROOT), env=rsys_env, text=True, capture_output=True, timeout=240,
            )
            dt = round(time.perf_counter() - t0, 2)
            out = (proc.stdout or "") + "\n" + (proc.stderr or "")
            log_ev({"tool": "write_and_test_model", "code_chars": len(code), "rc": proc.returncode, "seconds": dt, "tail": out[-2000:]})
            print(f"  [cargo test] rc={proc.returncode} ({dt}s, {len(code)}c)", flush=True)
            return False, f"cargo test rc={proc.returncode}\n" + out[-4000:]

        if name == "finish":
            summary = fn_args.get("summary", "")
            log_ev({"event": "finish", "summary": summary})
            print("\n=== MODELING AGENT FINISHED ===\n" + summary, flush=True)
            return True, "ok"

        return False, f"Unknown tool: {name}"

    seed_block = ""
    if a.seed_facts and a.seed_facts.exists():
        seed_block = f"\n\nPre-mined verified facts (`{a.seed_facts.name}`):\n```json\n{a.seed_facts.read_text(encoding='utf-8')[:12000]}\n```"

    user_prompt = (
        f"Current `src/lib.rs` in `{a.crate_dir}`:\n```rust\n{lib_rs.read_text(encoding='utf-8')}\n```"
        f"{seed_block}\n\n"
        "Use `run_docmem` to find & verify any needed facts, update `src/lib.rs` via `write_and_test_model` "
        "until `cargo test` exits with `rc=0`, and then call `finish`."
    )

    try:
        if a.provider == "anthropic":
            _run_anthropic_loop(a, system_prompt, user_prompt, exec_tool, log_ev)
        else:
            _run_openai_loop(a, system_prompt, user_prompt, exec_tool, log_ev)
    finally:
        if watcher is not None:
            watcher.terminate()
            try:
                watcher.wait(timeout=5)
            except subprocess.TimeoutExpired:
                watcher.kill()
        print(f"[logs] docmem={docmem_trace} | rsysdsl={rsysdsl_trace} | agent={agent_trace}", flush=True)


if __name__ == "__main__":
    main()
