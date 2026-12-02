#!/usr/bin/env python3
"""Layer-by-layer small-model agent for authoring rsysdsl models locally or via API.

Designed specifically for small/fast LLMs (e.g., local CPU Gemma 4 E2B/E4B via Ollama,
or Google AI Studio Gemma 4 / Gemini Flash-Lite):

Instead of asking a small model to one-shot or rewrite a 260-line `src/lib.rs` (~2,000 tokens
per turn, 5-10 min on 2 CPU cores), this agent splits the out-of-source crate into 4 tiny
layer files plus an immutable `src/lib.rs` (keeping `build_model()` and tests untouched):

  1. src/types.rs        (items, ports, interfaces)        -> cargo check
  2. src/requirements.rs (requirements + provenance)       -> cargo check
  3. src/subsystems.rs   (part defs + #[sysml::satisfy])   -> cargo check
  4. src/context.rs      (1 top-level part + connects)     -> full `rsysdsl check`
                                                              (rustc + emit + OMG audit + lint)

Each turn generates only ~150-350 tokens (~25-55s on 2 vCPUs at 6-8 tok/s) and is
compiler-gated before moving to the next layer.

Zero third-party Python dependencies (stdlib only).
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


def to_pascal(name: str) -> str:
    parts = [p for p in re.split(r"[^A-Za-z0-9]+", name) if p]
    return "".join(p[:1].upper() + p[1:] for p in parts) or "System"


def to_snake(name: str) -> str:
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name)
    parts = [p.lower() for p in re.split(r"[^A-Za-z0-9]+", s) if p]
    return "_".join(parts) or "system"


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


def call_gemini(model: str, api_key: str, messages: list[dict[str, str]]) -> tuple[str, dict]:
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
        "generationConfig": {"temperature": 0.0, "maxOutputTokens": 1500},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    t0 = time.monotonic()
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Gemini API HTTP {exc.code}: {body}") from exc
    elapsed = time.monotonic() - t0
    candidates = data.get("candidates") or []
    if not candidates:
        raise RuntimeError(f"Gemini API returned no candidates: {data}")
    text = "".join(p.get("text", "") for p in candidates[0].get("content", {}).get("parts", []))
    return text, {"elapsed_s": round(elapsed, 2)}


def call_ollama(
    model: str,
    ollama_url: str,
    messages: list[dict[str, str]],
    think: bool = False,
    temperature: float = 0.0,
) -> tuple[str, dict]:
    url = f"{ollama_url.rstrip('/')}/api/chat"
    payload = {
        "model": model,
        "messages": messages,
        "stream": False,
        "think": think,
        "options": {"temperature": temperature, "num_ctx": 4096, "num_predict": 1000},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=300) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    elapsed = time.monotonic() - t0
    ec = data.get("eval_count", 0)
    ed = max(data.get("eval_duration", 1) / 1e9, 0.01)
    text = data.get("message", {}).get("content", "")
    return text, {
        "elapsed_s": round(elapsed, 2),
        "gen_tokens": ec,
        "tok_s": round(ec / ed, 1),
    }


def extract_rust_code(text: str) -> str | None:
    blocks = re.findall(r"```(?:rust|rs)?\s*\n(.*?)```", text, flags=re.DOTALL)
    if blocks:
        return max(blocks, key=len).strip() + "\n"
    if "#[sysml::" in text:
        return text.strip() + "\n"
    return None


def indent_block(code: str, spaces: int = 4) -> str:
    pad = " " * spaces
    return "\n".join((pad + line if line.strip() else "") for line in code.splitlines())


def assemble_lib_rs(crate_dir: Path, pascal: str, layers: dict[str, str]) -> None:
    """Stitch the 4 layer snippets into a pure declarative `src/lib.rs` (no `include!`)."""
    src = crate_dir / "src"
    types_body = indent_block(layers.get("types", ""))
    reqs_body = indent_block(layers.get("requirements", ""))
    subs_body = indent_block(layers.get("subsystems", ""))
    ctx_body = indent_block(layers.get("context", ""))

    # Include `#[sysml::import(...)]` only when the layer actually uses items/units so
    # OMG stdlib & lint stay clean at every stage.
    subs_imports = [f'#[sysml::import("{pascal}Types::*")]']
    if "unit =" in layers.get("subsystems", ""):
        subs_imports.append('#[sysml::import("SI::*")]')
    if "String" in layers.get("subsystems", "") or "bool" in layers.get("subsystems", ""):
        subs_imports.append('#[sysml::import("ScalarValues::*")]')
    subs_import_block = "\n".join(subs_imports)

    (src / "lib.rs").write_text(
        f"""//! `{pascal}` layered system model (authored by `layered_agent.py`).
#![allow(unused_imports)]

use sysml_dsl::prelude::*;

#[sysml::package(name = "{pascal}Types")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod types {{
    use super::*;
{types_body}
}}

#[sysml::package(name = "{pascal}Requirements")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod requirements {{
    use super::*;
{reqs_body}
}}

#[sysml::package(name = "{pascal}Subsystems")]
{subs_import_block}
pub mod subsystems {{
    use super::requirements::*;
    use super::types::*;
    use super::*;
{subs_body}
}}

#[sysml::package(name = "{pascal}Context")]
#[sysml::import("{pascal}Types::*")]
#[sysml::import("{pascal}Subsystems::*")]
pub mod context {{
    use super::subsystems::*;
    use super::types::*;
    use super::*;
{ctx_body}
}}

pub fn build_model() -> Model {{
    let mut packages = sysml_std::std_packages();
    packages.extend([
        types::sysml_package(),
        requirements::sysml_package(),
        subsystems::sysml_package(),
        context::sysml_package(),
    ]);
    Model::new(packages)
}}

#[cfg(test)]
mod tests {{
    use super::*;

    #[test]
    fn model_builds_and_emits() {{
        let model = build_model();
        let sysml = sysml_emit::emit_model(&model);
        assert!(sysml.contains("package {pascal}Context"));
    }}
}}
""",
        encoding="utf-8",
    )


def run_rustc_only(rsysdsl_bin: str, crate_dir: Path) -> tuple[bool, str]:
    """Run `rsysdsl check` and treat passing rustc (or full pass) as stage-pass for layers 1-3."""
    chk = subprocess.run(
        [rsysdsl_bin, "check", str(crate_dir), "--no-lint", "--format", "json"],
        capture_output=True,
        text=True,
        check=False,
    )
    try:
        data = json.loads(chk.stdout)
    except json.JSONDecodeError:
        return False, (chk.stdout + chk.stderr).strip()
    if data.get("stage_reached") != "rustc" or data.get("ok"):
        return True, "rustc OK"
    lines = []
    for i, d in enumerate(data.get("diagnostics", []), 1):
        loc = f"{d.get('file') or 'src'}:{d.get('line') or '?'}"
        lines.append(f"{i}. `{loc}` — {d.get('message')}\n   {d.get('fix')}")
    return False, "\n".join(lines)


def run_full_check(rsysdsl_bin: str, crate_dir: Path) -> tuple[bool, str]:
    chk = subprocess.run(
        [rsysdsl_bin, "check", str(crate_dir), "--format", "markdown"],
        capture_output=True,
        text=True,
        check=False,
    )
    return chk.returncode == 0, (chk.stdout + chk.stderr).strip()


def run_elevate(rsysdsl_bin: str, crate_dir: Path, snake: str) -> tuple[int, str]:
    """Run `rsysdsl elevate` on the emitted .sysml and return (proposal_count, markdown)."""
    sysml_path = crate_dir / "target" / f"{snake}.sysml"
    if not sysml_path.is_file():
        return 0, ""
    j_out = subprocess.run(
        [rsysdsl_bin, "elevate", "--files", str(sysml_path), "--format", "json"],
        capture_output=True,
        text=True,
        check=False,
    )
    if j_out.returncode != 0:
        return 0, ""
    try:
        count = int(json.loads(j_out.stdout).get("proposal_count", 0))
    except (json.JSONDecodeError, ValueError):
        return 0, ""
    if count == 0:
        return 0, ""
    m_out = subprocess.run(
        [rsysdsl_bin, "elevate", "--files", str(sysml_path), "--format", "markdown"],
        capture_output=True,
        text=True,
        check=False,
    )
    return count, m_out.stdout.strip()


def strip_mod_wrapper(code: str) -> str:
    """If a small model accidentally wraps layer code in `pub mod ... { ... }`, keep inner items."""
    lines = [l for l in code.splitlines() if not l.strip().startswith("use sysml_dsl::") and not l.strip().startswith("use super::")]
    return "\n".join(lines).strip() + "\n"


def run_layer(
    layer_name: str,
    crate_dir: Path,
    pascal: str,
    layers: dict[str, str],
    prompt: str,
    call_llm,
    check_fn,
    max_retries: int,
    transcript: list[dict],
) -> bool:
    messages = [{"role": "user", "content": prompt}]
    for attempt in range(1, max_retries + 1):
        temp = 0.0 if attempt == 1 else 0.2
        print(f"[{layer_name} attempt {attempt}/{max_retries}] calling LLM...", file=sys.stderr, flush=True)
        reply, stats = call_llm(messages, temp)
        messages.append({"role": "assistant", "content": reply})
        code = extract_rust_code(reply)
        if not code:
            err = "No ```rust code block found. Return ONLY the Rust items inside one ```rust ... ``` block."
            transcript.append({"layer": layer_name, "attempt": attempt, "ok": False, "stats": stats, "error": err})
            messages.append({"role": "user", "content": err})
            continue
        layers[layer_name] = strip_mod_wrapper(code)
        assemble_lib_rs(crate_dir, pascal, layers)
        ok, diag = check_fn()
        transcript.append(
            {"layer": layer_name, "attempt": attempt, "ok": ok, "stats": stats, "diag": diag}
        )
        print(
            f"[{layer_name} attempt {attempt}] {'PASS' if ok else 'FAIL'} "
            f"({stats.get('elapsed_s')}s, {stats.get('tok_s', '-')} tok/s)",
            file=sys.stderr,
            flush=True,
        )
        if ok:
            return True
        messages.append(
            {
                "role": "user",
                "content": (
                    f"Compiler/checker failed for layer `{layer_name}`:\n\n{diag}\n\n"
                    f"Fix EVERY error above and return the COMPLETE updated `{layer_name}` "
                    "items inside one ```rust ... ``` block (NO `pub mod`, NO `use` lines)."
                ),
            }
        )
    return False


def main() -> int:
    ap = argparse.ArgumentParser(description="Layer-by-layer mini-model rsysdsl agent")
    ap.add_argument("--provider", choices=["ollama", "gemini"], required=True)
    ap.add_argument("--model", required=True, help="e.g. gemma4:e2b or gemma-4-e4b-it")
    ap.add_argument("--task", required=True, help="System modeling prompt")
    ap.add_argument("--name", default="mini_model", help="System / crate name")
    ap.add_argument("--dir", type=Path, default=None, help="Out-of-source crate dir (default: temp dir)")
    ap.add_argument("--max-retries", type=int, default=3, help="Max attempts per layer")
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--think", action="store_true", help="Enable Ollama thinking mode")
    ap.add_argument("--no-elevate", action="store_true", help="Skip Stage 5 `rsysdsl elevate` hierarchy refactor pass")
    ap.add_argument("--out-dir", type=Path, default=None, help="Save transcript & summary here")
    args = ap.parse_args()

    api_key = os.environ.get("GEMINI_API_KEY", "")
    if args.provider == "gemini" and not api_key:
        print("error: set GEMINI_API_KEY environment variable", file=sys.stderr)
        return 2

    def call_llm(msgs: list[dict[str, str]], temp: float = 0.0) -> tuple[str, dict]:
        if args.provider == "gemini":
            return call_gemini(args.model, api_key, msgs)
        return call_ollama(args.model, args.ollama_url, msgs, think=args.think, temperature=temp)

    rsysdsl_bin = find_rsysdsl_bin()
    snake = to_snake(args.name)
    pascal = to_pascal(args.name)

    cleanup_tmp = args.dir is None
    crate_dir = args.dir if args.dir else Path(tempfile.mkdtemp(prefix=f"rsysdsl_layered_{snake}_")) / snake

    try:
        sc = subprocess.run(
            [rsysdsl_bin, "new", snake, "--dir", str(crate_dir)],
            capture_output=True,
            text=True,
            check=False,
        )
        if sc.returncode != 0:
            print(f"error: scaffold failed: {sc.stderr}", file=sys.stderr)
            return 2

        lock = REPO_ROOT / "Cargo.lock"
        if lock.is_file():
            shutil.copy2(lock, crate_dir / "Cargo.lock")

        layers: dict[str, str] = {"types": "", "requirements": "", "subsystems": "", "context": ""}
        assemble_lib_rs(crate_dir, pascal, layers)
        transcript: list[dict] = []
        t0 = time.monotonic()

        # Layer 1: types (concrete few-shot example — NO subsystems/parts here!)
        p_types = f"""Write ONLY items, ports, and interfaces for layer `types` (DO NOT write subsystems/parts, `pub mod`, or `use`).

FOLLOW THIS EXACT EXAMPLE PATTERN:
```rust
#[sysml::interface(abstract)]
pub struct {pascal}Channel {{}}

#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct PowerFlow {{
    #[sysml::attr(default = 300.0, unit = "W")]
    pub power: Quantity<f64>,
}}

#[sysml::port]
#[derive(Debug, Clone, Copy, Default)]
pub struct PowerPort {{
    #[sysml::out_item]
    pub flow: PowerFlow,
}}

#[sysml::interface]
#[sysml::specializes({pascal}Channel)]
pub struct PowerLink {{
    #[sysml::end] pub src: PowerPort,
    #[sysml::end] pub dst: Conjugated<PowerPort>,
}}
```

RULES:
- Every struct MUST have `#[sysml::item]`, `#[sysml::port]`, or `#[sysml::interface]` right above it.
- Every `#[sysml::out_item]` field MUST be a `#[sysml::item]` struct (NEVER `Quantity<f64>`).
- Every `#[sysml::interface]` connects SAME port type (`P` and `Conjugated<P>`) and has `#[sysml::specializes({pascal}Channel)]`.
- Allowed SI units: `s`, `m`, `kg`, `N`, `W`, `V`, `A`, `K`, `Hz`, `Pa`, `J`.

TASK (define ONLY the items, ports, and interfaces needed):
{args.task}

Return ONLY the Rust structs inside one ```rust ... ``` block."""

        ok = run_layer(
            "types",
            crate_dir,
            pascal,
            layers,
            p_types,
            call_llm,
            lambda: run_rustc_only(rsysdsl_bin, crate_dir),
            args.max_retries,
            transcript,
        )

        # Layer 2: requirements
        if ok:
            p_reqs = f"""Write ONLY `#[sysml::requirement]` structs for layer `requirements` (NO `pub mod`, NO `use`).

FOLLOW THIS EXACT EXAMPLE:
```rust
#[sysml::requirement(id = "REQ-001")]
#[sysml::rationale("Source: Spec §1")]
#[sysml::require_constraint(actual_power <= max_power)]
#[derive(Debug, Clone, Copy)]
pub struct PowerBudgetReq {{
    #[sysml::attr(default = 300.0, unit = "W")]
    pub max_power: Quantity<f64>,
    #[sysml::attr(unit = "W", evidence)]
    pub actual_power: Quantity<f64>,
}}
```
- Compare TWO `Quantity<f64>` fields (`actual_power <= max_power`), NEVER a raw float literal.

TASK:
{args.task}

Return ONLY the `#[sysml::requirement]` structs inside one ```rust ... ``` block."""
            ok = run_layer(
                "requirements",
                crate_dir,
                pascal,
                layers,
                p_reqs,
                call_llm,
                lambda: run_rustc_only(rsysdsl_bin, crate_dir),
                args.max_retries,
                transcript,
            )

        # Layer 3: subsystems
        if ok:
            p_subs = f"""Write ONLY `#[sysml::part]` subsystem structs for layer `subsystems` (NO `pub mod`, NO `use`, NO top-level `{pascal}System`).

AVAILABLE PORTS (`types`):
```rust
{layers['types']}
```

AVAILABLE REQUIREMENTS (`requirements`):
```rust
{layers['requirements']}
```

FOLLOW THIS EXACT EXAMPLE:
```rust
#[sysml::part]
#[sysml::satisfy(req = PowerBudgetReq, id = "REQ-001")]
#[derive(Debug, Clone, Copy)]
pub struct Controller {{
    #[sysml::attr(default = 24.0, unit = "V")]
    pub voltage: Quantity<f64>,
    #[sysml::port]
    pub power_in: Conjugated<PowerPort>,
    #[sysml::port]
    pub cmd_out: CommandPort,
}}
```
- Put `#[sysml::satisfy(req = ..., id = "...")]` on the realizing subsystem for EVERY requirement above.
- Output ports: `SomePort`. Input ports: `Conjugated<SomePort>`.

TASK:
{args.task}

Return ONLY the subsystem `#[sysml::part]` structs inside one ```rust ... ``` block."""
            ok = run_layer(
                "subsystems",
                crate_dir,
                pascal,
                layers,
                p_subs,
                call_llm,
                lambda: run_rustc_only(rsysdsl_bin, crate_dir),
                args.max_retries,
                transcript,
            )

        # Layer 4: context (full rsysdsl check: rustc + emit + OMG stdlib audit + lint)
        if ok:
            p_ctx = f"""Write ONLY ONE top-level `#[sysml::part]` struct `pub struct {pascal}System` for layer `context` (NO `pub mod`, NO `use`).

AVAILABLE INTERFACES (`types`):
```rust
{layers['types']}
```

AVAILABLE SUBSYSTEMS (`subsystems`):
```rust
{layers['subsystems']}
```

FOLLOW THIS EXACT EXAMPLE:
```rust
#[sysml::part]
#[sysml::connect(interface = PowerLink, name = "panelToCtrl", from = solar_panel.power_out, to = controller.power_in)]
#[derive(Debug, Clone, Copy)]
pub struct {pascal}System {{
    #[sysml::part] pub solar_panel: SolarPanel,
    #[sysml::part] pub controller: Controller,
}}
```
- `from` MUST be an un-conjugated `Port`, `to` MUST be `Conjugated<Port>`.

TASK:
{args.task}

Return ONLY `pub struct {pascal}System` inside one ```rust ... ``` block."""
            ok = run_layer(
                "context",
                crate_dir,
                pascal,
                layers,
                p_ctx,
                call_llm,
                lambda: run_full_check(rsysdsl_bin, crate_dir),
                args.max_retries,
                transcript,
            )

        # Layer 5 (optional): `rsysdsl elevate` hierarchy refactor pass with safe rollback
        elevate_proposals = 0
        elevate_applied = False
        if ok and not args.no_elevate:
            elevate_proposals, elevate_md = run_elevate(rsysdsl_bin, crate_dir, snake)
            if elevate_proposals > 0:
                saved_subsystems = layers["subsystems"]
                p_elev = f"""Refactor `subsystems` to extract shared abstract base parts based on `rsysdsl elevate` below.
DO NOT change any subsystem struct names or port field names (so `context` connections keep working).
DO NOT write `pub mod` or `use` lines.
IMPORTANT: Only specialize a `sysml-std` base if it is semantically accurate (e.g. do NOT make a Heater specialize ElectricMotor); otherwise use a clean `#[sysml::part(abstract)]` parent only.

CURRENT `subsystems`:
```rust
{saved_subsystems}
```

`rsysdsl elevate` PROPOSALS:
{elevate_md}

Return ONLY the refactored `subsystems` items inside one ```rust ... ``` block."""
                def check_elevated() -> tuple[bool, str]:
                    ok_chk, diag_chk = run_full_check(rsysdsl_bin, crate_dir)
                    if not ok_chk:
                        return False, diag_chk
                    new_cnt, _ = run_elevate(rsysdsl_bin, crate_dir, snake)
                    if "#[sysml::specializes(" not in layers["subsystems"] or new_cnt >= elevate_proposals:
                        return (
                            False,
                            "No refactoring applied: you returned the unchanged structs. "
                            "You MUST define an `#[sysml::part(abstract)]` parent struct and add "
                            "`#[sysml::specializes(<Parent>)]` + `#[sysml::port(redefines)]` on the child parts.",
                        )
                    return True, diag_chk

                elev_ok = run_layer(
                    "elevate",
                    crate_dir,
                    pascal,
                    layers,
                    p_elev,
                    call_llm,
                    check_elevated,
                    max(1, args.max_retries - 1),
                    transcript,
                )
                if elev_ok:
                    elevate_applied = True
                else:
                    # Safe rollback: never regress a passing Stage 4 model.
                    layers["subsystems"] = saved_subsystems
                    assemble_lib_rs(crate_dir, pascal, layers)

        summary = {
            "provider": args.provider,
            "model": args.model,
            "name": snake,
            "passed": ok,
            "elevate_proposals": elevate_proposals,
            "elevate_applied": elevate_applied,
            "total_attempts": len(transcript),
            "elapsed_s": round(time.monotonic() - t0, 2),
            "crate_dir": str(crate_dir),
        }
        print(json.dumps(summary, indent=2))
        if args.out_dir:
            args.out_dir.mkdir(parents=True, exist_ok=True)
            (args.out_dir / "summary.json").write_text(json.dumps(summary, indent=2))
            (args.out_dir / "transcript.json").write_text(json.dumps(transcript, indent=2))
            shutil.copy2(crate_dir / "src/lib.rs", args.out_dir / "lib.rs")
        return 0 if ok else 1
    finally:
        if cleanup_tmp and not args.out_dir:
            shutil.rmtree(crate_dir.parent, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
