#!/usr/bin/env python3
"""Per-run research and cost figures for the docmem-vs-wiki comparison, from the loop's logs.
Usage: summarize.py <run_id>... [--logs /home/user/work/runs]   Prints one JSON object per run."""
import argparse, json
from pathlib import Path

PRICES = (1.0, 5.0, 1.25, 0.10)  # Haiku 5.5 per million tokens: input, output, cache write, cache read
KB_TOOLS = {"run_docmem", "wiki_list", "wiki_read", "wiki_grep"}


def summarize(log: Path) -> dict:
    ev = [json.loads(x) for x in (log / "agent_trace.jsonl").read_text().splitlines() if x.strip()]
    kb = [e for e in ev if e.get("tool") in KB_TOOLS]
    tr = [json.loads(x) for x in (log / "transcript.jsonl").read_text().splitlines() if x.strip()] \
        if (log / "transcript.jsonl").exists() else []
    tin = tout = cw = cr = 0
    steps = 0
    peak = 0
    for r in tr:
        u = r.get("usage") or {}
        if r.get("kind") == "code_review" or not u:
            continue
        steps += 1
        tin += u.get("input_tokens", 0); tout += u.get("output_tokens", 0)
        cw += u.get("cache_creation_input_tokens", 0); cr += u.get("cache_read_input_tokens", 0)
        peak = max(peak, u.get("input_tokens", 0) + u.get("cache_creation_input_tokens", 0) + u.get("cache_read_input_tokens", 0))
    reviews = [e for e in ev if e.get("tool") == "finish_review"]
    console = (log / "console.log").read_text(errors="replace") if (log / "console.log").exists() else ""
    return {
        "run": log.name,
        "finished": any(e.get("event") == "finish" for e in ev),
        "steps": steps,
        "kb_calls": len(kb),
        "kb_calls_by_tool": {t: sum(1 for e in kb if e["tool"] == t) for t in sorted({e["tool"] for e in kb})},
        "kb_out_chars": sum(e.get("out_chars", 0) for e in kb),
        "kb_seconds": round(sum(float(e.get("seconds", 0) or 0) for e in kb if e.get("rc") != "timeout"), 2),
        "first_source_issues": len(reviews[0]["issues"]) if reviews else None,
        "coverage_rounds": sum(1 for e in ev if e.get("tool") == "coverage" and "round" in e),
        "peak_prompt_tokens": peak,
        "usd": round((tin * PRICES[0] + tout * PRICES[1] + cw * PRICES[2] + cr * PRICES[3]) / 1e6, 2),
        "exit": console.strip().splitlines()[-1] if console.strip() else "",
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("runs", nargs="+")
    ap.add_argument("--logs", type=Path, default=Path("/home/user/work/runs"))
    a = ap.parse_args()
    for r in a.runs:
        print(json.dumps(summarize(a.logs / r)))


if __name__ == "__main__":
    main()
