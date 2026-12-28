#!/usr/bin/env python3
"""Closed-loop Big-Brain (`Haiku` / `GPT-6-Luna` / `Gemini`) <-> `docmem` <-> `rsysdsl` modeling agent.

Encodes the exact prompt, scaffold-preservation, scoping, and full-tracing workflow proven
in the product-line modeling experiments:
  1. Preserves the full `rsysdsl new` scaffolded `src/lib.rs` (imports, 4-layer macros,
     `build_model()`, `audit_model_with_stdlib`, `lint_model`).
  2. Equips the modeling agent with `run_docmem` (scoped `find --scope`, `outline`,
     multi-handle `read`, `trace`, `note`, `next-fact`) guided by `MINI_SKILL.md`.
  3. Runs `cargo test` (`rustc` + Open-MBEE OMG stdlib audit + strict lint) after every edit
     until `rc=0`, then emits `.sysml` and runs `rsysdsl reconcile` when a KG export is present.
  4. Captures unified full-verbosity traces (`DOCMEM_TRACE=3`, `RSYSDSL_TRACE=3`,
     `rsysdsl/tools/trace_watch.py`, and `agent_trace.jsonl`) in `--log-dir`.

The pipeline on one page (phases, tools, what each check guarantees): rsysdsl docs/PIPELINE.md.
docmem is the knowledge-base library the loop calls: its `docmem` CLI and Python package (LLM client,
variant tagging) must be installed, e.g. run this script with docmem's venv Python.

WHICH ROUTE. For Claude Haiku (and every other Claude) use the Anthropic API: `--provider anthropic` with
`ANTHROPIC_API_KEY`. It must be said, because the default is `openai`. Everything else goes over `--provider openai`: a
corporate gateway (`DOCMEM_API_BASE` + `DOCMEM_AUTH=token-cmd` + `DOCMEM_CA_BUNDLE`), Google AI Studio
(`GEMINI_API_KEY`), a local server (Ollama, llama.cpp).

HOW IT IS BUILT. `main` prepares the crate, the prompts and `exec_tool`, which runs the tools and holds every modeling rule.
`_run_anthropic_loop` and `_run_openai_loop` only carry the conversation; they take the same arguments and guard the run in the
same way. A harness of your own for a local server fits into the OpenAI one. What differs, how to merge, and the rules to
keep: HARNESS.md in this folder.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import os
from collections.abc import Mapping
from pathlib import Path
import re
import subprocess
import sys
import time

# This file lives in rsysdsl (tools/modeling_loop/); the rsysdsl checkout is two levels up.
REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import wiki_kb  # noqa: E402  (`--kb-mode wiki`)


def _docmem_repo() -> Path | None:
    """The docmem checkout: $DOCMEM_REPO, else the source tree of the installed `docmem` package (an editable
    install), else a sibling `docmem` folder next to this rsysdsl checkout."""
    cands = []
    if os.environ.get("DOCMEM_REPO"):
        cands.append(Path(os.environ["DOCMEM_REPO"]))
    try:
        import docmem  # the loop needs the docmem package anyway (llm client, variant_tag)
        cands.append(Path(docmem.__file__).resolve().parent.parent)
    except ImportError:
        pass
    cands.append(REPO_ROOT.parent / "docmem")
    for c in cands:
        if (c / "MINI_SKILL.md").exists():
            return c
    return None


def _docmem_mini_skill() -> str:
    """docmem's guide for the agent (find / read / trace / note / next-fact), read from the docmem checkout."""
    repo = _docmem_repo()
    if repo is None:
        raise SystemExit("modeling_agent_loop: docmem's MINI_SKILL.md not found; install docmem from a checkout "
                         "(`pip install -e <docmem>`) or set DOCMEM_REPO")
    return (repo / "MINI_SKILL.md").read_text(encoding="utf-8")


def _docmem_bin() -> Path:
    """$DOCMEM_BIN, else the venv running the loop, else the docmem checkout's .venv, else PATH."""
    if os.environ.get("DOCMEM_BIN"):
        return Path(os.environ["DOCMEM_BIN"])
    repo = _docmem_repo()
    for cand in (Path(sys.executable).parent / "docmem", *([repo / ".venv" / "bin" / "docmem"] if repo else [])):
        if cand.exists():
            return cand
    return Path(shutil.which("docmem") or "docmem")


V2_RULES = (
    "\n\n### Research protocol (loop v2)\n"
    "- `read` at most 3 handles per call; long outputs are cut and the cut handles are listed for you to re-read.\n"
    "- `next-fact` is a *targeted* extractor: after `find` shows a spec-dense section, run "
    "`['next-fact', '--db', '<KB>', '--scope', '<SCOPE>', '--section', '<exact section path from the Source: line>', '--batch', '8']` "
    "to get verified facts (claim, fields, verbatim quote, line). Prefer it for numeric specs; it is cheap.\n"
    "\n### Quality bar (loop v2, checked before `finish`)\n"
    "- **Per-attribute provenance:** every `#[sysml::attr(default = ...)]` has a `///` line directly above it: "
    "`/// Source: <section path exactly as docmem prints it> (line N): \"<short verbatim quote>\"`. Requirement "
    "`rationale` cites the same way and quotes the sentence that states the requirement.\n"
    "- **Hierarchy & reuse:** define each kind of equipment ONCE and reuse it. Put what several variants/instances "
    "share in an `#[sysml::part(abstract)]` parent (with the shared part usages and attributes), then "
    "`#[sysml::specializes(Parent)]` per variant/instance and `#[sysml::attr(redefines = \"camelCaseName\", ...)]` "
    "only for values that differ. Instances named in the goal or the sources (e.g. specific units, builds or releases) are parts that "
    "specialize their class and compose the shared hardware defs; never copy a def per instance.\n"
    "- **No orphans:** every concrete part def is either used as a part usage, specialized, or is the single "
    "top-level context. Variants must specialize their base, not float beside it.\n"
)


PACKAGE_FILES = ("types.rs", "requirements.rs", "subsystems.rs", "context.rs")

V3_RULES = (
    "\n\n### Workflow (loop v3): skeleton first, then fill\n"
    "The crate is split: one file per package, @FILES@. `src/lib.rs` (`build_model` + `sysml_checks!`) is fixed; never write it. Each package file holds "
    "the whole `#[sysml::package(..., require_source)] pub mod ... { ... }` block, doc comment included.\n"
    "1. **Research** with `run_docmem` until you know the parts, the instances named in the goal, and the stated limits.\n"
    "2. **Skeleton phase.** Write all four files with the real architecture: abstract bases, `specializes`, part "
    "usages (`mult` for counts), ports, interfaces, connections, requirement shells, and every attribute where it "
    "belongs, but with `tbd_value = \"skeleton: ...\"` and no numbers. `default =` / `value =` are refused in this "
    "phase. The check (rustc + strict audit + lint) runs after each write; fix it while the files are small. When it "
    "passes, the loop accepts the skeleton and switches to the fill phase.\n"
    "3. **Fill phase.** Replace TBDs with values, one package at a time, using `edit_file` for small changes. Each "
    "value gets `/// Source: <path exactly as docmem printed it> (line N): \"<verbatim quote>\"` (a missing source is "
    "a compile error). Keep a TBD with its reason where the sources give no value. After each passing check the loop "
    "lists Source lines whose path or quote does not match what you read; fix them.\n"
    "4. **Finish.** `finish` runs a structural review, the source check and a rubric; fix what it reports, then call "
    "`finish` again.\n"
    "- The topic pages the guide lists (`power.md`, `behaviour.md`, ...) come from `rsysdsl_reference`, topic `power`: read "
    "one before you write that part of the model. It also has short answers (skeleton, override, multiplicity, tbd, "
    "source, units, requirement, connect, instances) for when you are unsure of the syntax.\n"
)

VARIANT_PLAN_RULES = (
    "\n\n### Shared parts first (`plan_variants`)\n"
    "Before the first `write_files`, call `plan_variants` once: name the abstract base and its variants, and for every "
    "component say per variant whether the sources say it `has` it, say it `lacks` it, or leave it `unstated`, and "
    "whether the sources describe it as part of the shared platform (the common design all variants are built on). "
    "Unstated is not absent: a page about one variant usually lists only what is special about it. The loop answers "
    "with where each component goes; follow it in the skeleton. Shared components are part usages on the abstract "
    "base, inherited by every variant; a variant redefines the usage only where its count or type differs.\n"
)

CODE_REVIEW_SYSTEM = (
    "You are a senior systems-modeling reviewer. You review an `rsysdsl` model (Rust structs with `#[sysml::...]` "
    "attributes that compile to SysML v2) the way an experienced object-oriented designer reviews code: for reuse "
    "and for a clear class hierarchy. You do not check facts or values; the sources were checked elsewhere."
)

CODE_REVIEW_PROMPT = (
    "Goal of the model: {goal}\n\n"
    "Review the model below for reuse and hierarchy only:\n"
    "1. Parts, ports or attributes declared again in several sibling definitions that belong once on their common "
    "base (`#[sysml::part(abstract)]`), with a redefinition where a variant differs.\n"
    "2. Variants or instances that should specialize a base but stand beside it, or a base that is missing.\n"
    "3. Values or parts placed on the wrong level (an instance-specific value on the class, a class-wide value "
    "repeated on each instance, an assembly property on a component).\n"
    "4. Copy-pasted structures (the same group of parts in several places) that should be one reusable part "
    "definition used several times.\n"
    "5. Hierarchy that is hard to read: one definition owning many unrelated parts with no grouping into "
    "subsystems, or long chains of single-child wrappers.\n"
    "6. Names that do not say what an element is.\n\n"
    "Rules: do not ask for new facts, values or sources; never suggest deleting a sourced value; keep every "
    "`/// Source:` line with the value it belongs to. Give at most 8 findings, most important first, each one line: "
    "the file, the element, and the concrete change (what moves where, what specializes what). If the model has "
    "no such issue, answer exactly `NO ISSUES`.\n\n"
    "{code}"
)


VARIATION_RULES = (
    "\n\n### Product line as a SysML variation\n"
    "Besides the variants that specialize the abstract base, declare the product line as a variation: an enum "
    "`#[sysml::variation(of = <Base>)]` with one entry per variant, and in the top-level context a usage "
    "`#[sysml::part(variation = <Enum>)] pub selected: <Base>` beside the instances. See `rsysdsl_reference` "
    "topic `variation`.\n"
)


def _plan_variants(fn_args: dict) -> tuple[str, dict]:
    """Classify each component of a product line as base / variant-specific from a has/lacks/unstated table."""
    base = str(fn_args.get("base") or "the abstract base").strip()
    variants = [str(v).strip() for v in (fn_args.get("variants") or []) if str(v).strip()]
    rows = fn_args.get("rows") or []
    if len(variants) < 2:
        return ("No product line (fewer than 2 variants): nothing to place. Write the skeleton.",
                {"base": base, "variants": variants, "placement": {}})
    on_base, specific, review = [], [], []
    placement: dict[str, str] = {}
    for r in rows:
        if not isinstance(r, dict):
            continue
        part = str(r.get("part") or "").strip()
        if not part:
            continue
        per = {str(k).strip(): str(v).strip().lower() for k, v in (r.get("variants") or {}).items()}
        st = [per.get(v, "unstated") for v in variants]
        has = [v for v, x in zip(variants, st) if x == "has"]
        lacks = [v for v, x in zip(variants, st) if x == "lacks"]
        platform = bool(r.get("platform"))
        if not lacks and (len(has) == len(variants) or (platform and has) or (platform and not has)):
            on_base.append(part); placement[part] = "base"
        elif lacks and len(has) >= 2:
            specific.append(f"{part}: in {', '.join(has)} (not in {', '.join(lacks)}); if those variants share a "
                            "parent between the base and them, put it there, else on each of them")
            placement[part] = "intermediate"
        elif not lacks and not platform and len(has) < len(variants):
            review.append(f"{part}: stated for {', '.join(has) or 'no variant'}, unstated for the others. If the sources "
                          "describe it as common design, put it on the base; if they tie it to these variants only, "
                          "keep it there")
            placement[part] = "review"
        else:
            specific.append(f"{part}: only in {', '.join(has) or '(none)'}")
            placement[part] = "variant"
    out = [f"Placement for `{base}` with variants {', '.join(variants)}:"]
    if on_base:
        out.append(f"- On `{base}` (inherited by every variant, declared once): " + ", ".join(on_base))
    if specific:
        out.append("- Variant-specific:\n  - " + "\n  - ".join(specific))
    if review:
        out.append("- Decide from the sources:\n  - " + "\n  - ".join(review))
    out.append("Now write the skeleton with this placement. A variant whose count of a shared part differs "
               "redefines the inherited usage instead of declaring a second one, and the base states the range of "
               "counts across the variants (`mult = \"2..4\"`), because a redefinition may only narrow it. "
               "See `rsysdsl_reference` topic `instances`.")
    return "\n".join(out), {"base": base, "variants": variants, "placement": placement}


PRODUCT_LINE_FILES = ("modules.rs", "core.rs", "features.rs", "products.rs")

PRODUCT_LINE_RULES = (
    "\n\n### Product line in layers (`--product-line on`)\n"
    "The crate has one file per layer package: `src/modules.rs` (every module once, module variants with "
    "`#[sysml::module(variant_of = M)]`, ports, enums and requirements about one module), `src/core.rs` (the "
    "`#[sysml::product_core]`: the modules every product has, wired once), `src/features.rs` (each "
    "`#[sysml::feature(core = C)]` adds the optional modules some products have and wires them to the core with "
    "`#[sysml::connect(from = x.port, to = core.usage.port)]`) and `src/products.rs` (each product is "
    "`#[sysml::product(core = C, features(F1, F2), adapt(usage = ModuleVariant))] pub struct P { .. }`, whose body "
    "holds only that product's own attributes: size, orbit, launch date, mission values).\n"
    "- Before the first `write_files`, call `plan_product_line` once with the products and, per component, which "
    "products have it (`has` / `lacks` / `unstated`, or a number when the count differs) and how a product adapts "
    "it. It answers with the core, the features and the module variants; follow it.\n"
    "- Write all four files in the first `write_files`; they compile together.\n"
    "- Values go where the source sentence puts them: a card's or module's value on its module (a variant "
    "redefines it), a value of one product (its size, orbit, mission) as an attribute on that product. Declare "
    "every attribute the goal asks for in the skeleton (TBD), then fill them.\n"
    "- A product never declares a part: a part only one product has goes in a feature that only that product "
    "selects. A part whose type or version differs per product is a module variant picked with `adapt`, not a "
    "second part. A count that differs per product: the core has the smallest count, a feature adds the rest as a "
    "second usage (`extra_x: [X; 2]`).\n"
    "- Every feature has at least one module part (lint PL002) and is selected by at least one product.\n"
    "- Check with `rsysdsl_reference` topic `product_line` when unsure of the syntax.\n"
)

PRODUCT_LINE_RUBRIC = (
    "6. Every part all products have is in the core, declared once; `src/products.rs` declares no part.\n"
    "7. Each optional part is in a feature selected by exactly the products the sources give it to.\n"
    "8. A part whose type, version or processor differs per product is a module variant (`variant_of`) picked with "
    "`adapt`, not a second part; a count that differs is a core count plus a feature's extra usage.\n"
    "9. Every quantity the goal names that the passages you read state has a sourced value: module values on the "
    "module, per-product values (size, orbit, launch) on the product.\n"
)


def _pl_status(val) -> tuple[str, int | None]:
    """`has` / `lacks` / `unstated` or a count (a number, or a string of digits) -> (status, count)."""
    if isinstance(val, bool):
        return ("has" if val else "lacks"), None
    if isinstance(val, (int, float)):
        n = int(val)
        return ("has", n) if n > 0 else ("lacks", 0)
    txt = str(val or "").strip().lower()
    if txt.isdigit():
        n = int(txt)
        return ("has", n) if n > 0 else ("lacks", 0)
    if txt in ("has", "yes", "true", "y"):
        return "has", None
    if txt in ("lacks", "no", "none", "false", "n", "absent", "-"):
        return "lacks", None
    if txt in ("", "unstated", "unknown", "?", "n/a", "na", "tbd"):
        return "unstated", None
    # any other text is a value the product has ("1U", "octavo"): the product has the part
    return "has", None


def _pl_label(val) -> str:
    """The free-text value of a status cell ("1U", "octavo"), or "" for has / lacks / unstated / a count."""
    txt = str(val if not isinstance(val, bool) else "").strip()
    if not txt or txt.isdigit() or txt.lower() in ("has", "lacks", "unstated", "yes", "no", "true", "false", "y", "n",
                                                     "none", "absent", "-", "unknown", "?", "n/a", "na", "tbd"):
        return ""
    return txt


def _base_adaptations(adapted: dict[str, str], has: list[str]) -> dict[str, str]:
    """Drop adaptations that are the base version: a value shared by most products that have the part (the
    model listed `stm32` for every satellite and `mcxn` for one: only `mcxn` is a variant)."""
    if not adapted:
        return {}
    from collections import Counter
    common, n = Counter(v.lower() for v in adapted.values()).most_common(1)[0]
    if n >= 2 or (len(adapted) == len(has) and len(has) > 1 and n * 2 > len(has)):
        return {p: v for p, v in adapted.items() if v.lower() != common}
    return adapted


def _snake(name: str) -> str:
    return "_".join(w.lower() for w in re.split(r"[^A-Za-z0-9]+", name) if w)


def _camel(name: str) -> str:
    return "".join(w[:1].upper() + w[1:] for w in re.split(r"[^A-Za-z0-9]+", name) if w)


def _plan_rows(raw) -> tuple[list, str]:
    """The `rows` argument as a list. A weaker model sends it as a JSON string, sometimes malformed: parse
    a valid one, and say what is wrong with a broken one (``("", error)``)."""
    if isinstance(raw, str):
        try:
            raw = json.loads(raw)
        except ValueError as exc:
            return [], (f"`rows` must be a list of objects, not a string; the string you sent is not valid JSON "
                        f"({exc}). Send `rows` as a JSON array of objects, each with `part` and `products`.")
    if not isinstance(raw, list):
        return [], "`rows` must be a list of objects, each with `part` and `products`."
    return raw, ""


def _plan_product_line(fn_args: dict) -> tuple[str, dict]:
    """Place each component of a product line: core, a feature (grouped by which products have it), a module
    variant (adapted per product), or a core count plus a feature's extra usage. Deterministic, so a small
    model gets the layering from its own has / lacks table instead of having to work it out."""
    core_name = str(fn_args.get("core") or "the core").strip()
    products = [str(v).strip() for v in (fn_args.get("products") or []) if str(v).strip()]
    raw_rows, err = _plan_rows(fn_args.get("rows") or [])
    rows = [r for r in raw_rows if isinstance(r, dict) and str(r.get("part") or "").strip()]
    plan = {"core_name": core_name, "products": products, "core": [], "features": {}, "variants": [],
            "review": [], "placement": {}}
    if err or (len(products) >= 2 and not rows):
        plan["error"] = err or "no rows: list every component with `part` and `products`."
        return "ERROR: nothing was planned. " + plan["error"] + " Then call `plan_product_line` again.", plan
    if len(products) < 2:
        return ("No product line (fewer than 2 products): nothing to place. Write the skeleton.", plan)
    groups: dict[tuple[str, ...], dict] = {}
    plan["notes"] = []
    # a word that also labels a core part is a category (power, structure), not the sources' name of an option
    core_words = set()
    for r in rows:
        per = {str(k).strip(): v for k, v in (r.get("products") or r.get("variants") or {}).items()}
        sts = [_pl_status(per.get(p, "unstated"))[0] for p in products]
        if "lacks" not in sts and (all(x == "has" for x in sts) or r.get("platform")):
            core_words.add(str(r.get("group") or "").strip().lower())
    core_words.discard("")
    for r in rows:
        part = str(r["part"]).strip()
        per = {str(k).strip(): v for k, v in (r.get("products") or r.get("variants") or {}).items()}
        st = {p: _pl_status(per.get(p, "unstated")) for p in products}
        has = [p for p in products if st[p][0] == "has"]
        lacks = [p for p in products if st[p][0] == "lacks"]
        platform = bool(r.get("platform"))
        adapted = {str(k).strip(): str(v).strip() for k, v in (r.get("adapted") or {}).items()
                   if str(v).strip() and str(k).strip() in products}
        adapted = _base_adaptations(adapted, has)
        word = str(r.get("group") or "").strip()
        if word.lower() in core_words:
            word = ""
        labels = {p: _pl_label(per.get(p)) for p in has}
        if len({v.lower() for v in labels.values()}) > 1:
            plan["notes"].append(f"{part}: differs per product (" + ", ".join(f"{p} {v or 'has'}" for p, v in labels.items())
                                 + "). If the part itself differs, a module variant; if only a value, an attribute "
                                   "the product or the variant sets")
        counts = {p: st[p][1] for p in has if st[p][1] is not None}
        if not lacks and (len(has) == len(products) or platform):
            plan["core"].append(part)
            plan["placement"][part] = "core"
            if counts and len(set(counts.values())) > 1:
                low = min(counts.values())
                more = tuple(p for p in products if counts.get(p, low) > low)
                g = groups.setdefault(("extra", part, more), {"parts": [], "products": list(more), "word": word,
                                                              "extra_of": part})
                g["parts"].append(f"extra {part} (the core has {low}; " + ", ".join(
                    f"{p} has {counts[p]}" for p in more) + ")")
                plan["placement"][part] = f"core x{low} + feature extra"
        elif has and lacks:
            # same products and the same word in the sources: one feature; a different word, another one
            g = groups.setdefault((tuple(has), word.lower()), {"parts": [], "products": has, "word": word})
            g["parts"].append(part)
            plan["placement"][part] = "feature"
        elif has:
            plan["review"].append(f"{part}: stated for {', '.join(has)}, unstated for the others. If the sources call "
                                  "it common design, put it in the core; otherwise in a feature for these products")
            plan["placement"][part] = "review"
        else:
            plan["review"].append(f"{part}: no product is stated to have it; leave it out unless the goal needs it")
            plan["placement"][part] = "unplaced"
        for p, how in adapted.items():
            plan["variants"].append({"part": part, "product": p, "how": how,
                                     "variant": _camel(f"{part} {p}") or f"{part}Variant"})
    # a part without a word joins the one named group with the same products (parts that come together
    # are one feature); with several named groups for those products it stays on its own
    for key in [k for k in groups if k[0] != "extra" and not k[1]]:
        named = [k for k in groups if k[0] == key[0] and k[1]]
        if len(named) == 1:
            groups[named[0]]["parts"].extend(groups.pop(key)["parts"])
    for key, g in groups.items():
        if key and key[0] == "extra":
            name = f"Extra{_camel(g['extra_of'])}"
        elif g["word"]:
            name = _camel(g["word"])
        else:
            name = _camel(g["parts"][0]) + ("Option" if len(g["products"]) > 1 else "")
        base, i = name, 2
        while name in plan["features"]:
            name, i = f"{base}{i}", i + 1
        plan["features"][name] = {"products": g["products"], "parts": g["parts"]}
    return _product_line_text(plan), plan


def _product_line_text(plan: dict) -> str:
    out = [f"Placement for the product line {', '.join(plan['products'])}:"]
    out.append(f"- Core `{plan['core_name']}` (every product, declared once in `src/core.rs`): "
               + (", ".join(plan["core"]) or "(none)"))
    if plan["features"]:
        out.append("- Features (`src/features.rs`; one `#[sysml::feature(core = ...)]` each, its parts are modules):")
        for name, f in plan["features"].items():
            out.append(f"  - `{name}`: {', '.join(f['parts'])}; selected by {', '.join(f['products'])}")
    if plan["variants"]:
        out.append("- Module variants (`src/modules.rs`: `#[sysml::module(variant_of = <the part's module>)]` "
                   "redefining what differs; the product picks it with `adapt(<usage> = <Variant>)`):")
        for v in plan["variants"]:
            out.append(f"  - `{v['variant']}` for {v['product']}'s `{v['part']}`: {v['how']}")
    if plan["review"]:
        out.append("- Decide from the sources:\n  - " + "\n  - ".join(plan["review"]))
    if plan.get("notes"):
        out.append("- Values in your table that differ per product:\n  - " + "\n  - ".join(plan["notes"]))
    sel = []
    for p in plan["products"]:
        feats = [n for n, f in plan["features"].items() if p in f["products"]]
        adapt = [f"{_snake(v['part'])} = {v['variant']}" for v in plan["variants"] if v["product"] == p]
        what = f"features({', '.join(feats)})" if feats else "the core only (no `features(..)`)"
        sel.append(f"  - `{_camel(p)}`: {what}" + (f", adapt({', '.join(adapt)})" if adapt else ""))
    out.append("- Products (`src/products.rs`; no parts of their own, but their own attributes such as size or "
               "orbit):\n" + "\n".join(sel))
    out.append("Write all four files with this placement now. Use these names or better ones from the sources.")
    return "\n".join(out)


def _layer_label(sec: dict, plan: dict | None) -> str:
    """`  [layer: ...]` for a coverage section: a section that names one product feeds that product's features
    and variants, one that names a feature feeds the feature, an unnamed one is probably about a module."""
    if not plan or not plan.get("products"):
        return ""
    from docmem.facts import variant_tag
    tag = variant_tag(plan["products"], section_path=str(sec.get("path") or ""),
                      doc_title=str(sec.get("doc_title") or sec.get("title") or ""), uri=str(sec.get("uri") or ""))
    if tag:
        return f"  [layer: product {tag}: its features and module variants]"
    hay = " ".join(str(sec.get(k) or "") for k in ("path", "doc_title", "title")).lower()
    for name, f in (plan.get("features") or {}).items():
        words = [name] + [str(x).split(" (")[0] for x in f.get("parts", [])]
        if any(w and w.lower() in hay for w in words):
            return f"  [layer: feature {name}]"
    return "  [layer: no product named: probably a module or the core]"


def _ssl_context():
    """Return an SSLContext honoring DOCMEM_CA_BUNDLE when set (corporate TLS proxy)."""
    ca_bundle = os.environ.get("DOCMEM_CA_BUNDLE")
    if not ca_bundle:
        return None
    import ssl

    if not os.path.isfile(ca_bundle):
        raise SystemExit(f"modeling_agent_loop: DOCMEM_CA_BUNDLE={ca_bundle} is not a file")
    return ssl.create_default_context(cafile=ca_bundle)


def _resolve_api_token(api_key: str | None) -> str:
    """Resolve OpenAI-compatible bearer token (supporting DOCMEM_AUTH=token-cmd / local)."""
    mode = os.environ.get("DOCMEM_AUTH")
    if mode == "token-cmd":
        import shlex

        cmd = os.environ.get("DOCMEM_TOKEN_CMD")
        if not cmd:
            raise SystemExit("modeling_agent_loop: DOCMEM_AUTH=token-cmd requires DOCMEM_TOKEN_CMD")
        tok = subprocess.check_output(shlex.split(cmd), text=True).strip()
        if not tok:
            raise SystemExit("modeling_agent_loop: DOCMEM_TOKEN_CMD returned an empty token")
        return tok
    if mode == "local":
        return "none"
    return api_key or os.environ.get("DOCMEM_API_KEY") or os.environ.get("GEMINI_API_KEY") or "none"


def _http_timeout() -> float:
    return float(os.environ.get("MODELING_HTTP_TIMEOUT", "600"))


class _ApiError(Exception):
    """The model's server refused a request."""

    def __init__(self, code: int, body: str):
        super().__init__(f"HTTP {code}: {body[:500]}")
        self.code, self.body = code, body


def _post(url: str, headers, body: dict, retry_timeout: bool = True) -> dict:
    """POST with the standard library. Overload, server errors and lost connections are retried, anything else is an `_ApiError`.

    A 400 is not retried: the same request would fail again. The one the loops can repair is a prompt that is too long.
    ``headers`` is a function, called for each try, because a token from a command can expire while we wait."""
    import http.client
    import urllib.error
    import urllib.request

    ctx, raw = _ssl_context(), json.dumps(body).encode("utf-8")
    for attempt in range(6):
        req = urllib.request.Request(url, data=raw, headers={"content-type": "application/json", **headers()})
        try:
            with urllib.request.urlopen(req, timeout=_http_timeout(), context=ctx) as r:
                return json.load(r)
        except urllib.error.HTTPError as exc:
            err = _ApiError(exc.code, exc.read().decode("utf-8", "replace"))
            if exc.code not in (408, 429, 500, 502, 503, 504, 529) or _too_long(err.body):
                raise err from None
        except TimeoutError as exc:
            if not retry_timeout:
                raise
            err = exc
        except (urllib.error.URLError, ConnectionError, http.client.HTTPException) as exc:
            err = exc
        if attempt < 5:
            wait = 5 * (attempt + 1)
            print(f"  [retry] transient {str(err)[:200]}; sleeping {wait}s...", flush=True)
            time.sleep(wait)
    raise err


def _openai_chat_post(api_base: str, api_key: str | None, body: dict) -> dict:
    """POST a chat/completions request. A reply that takes longer than MODELING_HTTP_TIMEOUT (600 s) is not asked for again: a
    slow local model would only be as slow the next time."""
    return _post(api_base.rstrip("/") + "/chat/completions",
                 lambda: {"Authorization": f"Bearer {_resolve_api_token(api_key)}"}, body, retry_timeout=False)


# Used for --max-usd and the cost in progress.jsonl. A wrong price stops a run too early or too late, so check these when a model is added.
# Dollars per million tokens: input, output, cache write (5 minutes), cache read. A second row holds for longer prompts.
_PRICES = {
    "claude-haiku-5-5": (100_000, (0.10, 0.50, 0.125, 0.01), (0.50, 2.50, 0.625, 0.05)),
    "claude-haiku-4-5": (0, (1.0, 5.0, 1.25, 0.10), None),
    "claude-sonnet-5-6": (0, (2.0, 10.0, 2.5, 0.10), None),
    "claude-opus-5-6": (0, (4.0, 20.0, 5.0, 0.20), None),
}


def _prices(model: str, given: str | None, prompt_tokens: int) -> tuple[float, float, float, float] | None:
    """The prices for one response: ``--prices`` when given, else the model's own; None for a model not in the table."""
    if given:
        return tuple(float(x) for x in str(given).split(","))
    limit, short, long = next((v for k, v in _PRICES.items() if model.startswith(k)), (0, None, None))
    return long if long and prompt_tokens > limit else short


def _spend(args, model: str, usage: dict) -> None:
    prices = _prices(model, getattr(args, "prices", None), _prompt_tokens(usage))
    args._usd = getattr(args, "_usd", 0.0) + (_usage_usd(usage, prices) if prices else 0.0)


def _cap_reached(args, step: int, log_ev) -> bool:
    """The run has cost what --max-usd allows. It is checked before a step, so the last step can go a little over."""
    max_usd = getattr(args, "max_usd", None)
    if not max_usd or args._usd < max_usd:
        return False
    print(f"[agent] stopping: spent ${args._usd:.2f} >= --max-usd {max_usd}", flush=True)
    log_ev({"step": step, "event": "max_usd", "usd": round(args._usd, 3)})
    return True


def _start_spend(args) -> None:
    args._usd = 0.0
    if getattr(args, "max_usd", None) and not _prices(args.model, getattr(args, "prices", None), 0):
        raise SystemExit(f"modeling_agent_loop: no prices known for {args.model}; --max-usd needs --prices too")


def _openai_usage(usage: dict) -> dict:
    """OpenAI's token counts under Anthropic's names, for `_spend` and `_prompt_tokens`. OpenAI counts the cached tokens as part of the
    prompt, Anthropic beside it. A server that sends no counts gives zeros."""
    cached = (usage.get("prompt_tokens_details") or {}).get("cached_tokens") or 0
    return {"input_tokens": (usage.get("prompt_tokens") or 0) - cached, "cache_read_input_tokens": cached,
            "output_tokens": usage.get("completion_tokens") or 0}


def _takes_temperature(model: str) -> bool:
    """Claude models up to 4.6 take temperature 0; later ones, Haiku 5.5 among them, refuse the request when it is sent."""
    return re.match(r"claude-(3|(haiku|sonnet|opus)-4(-[0-6])?(-\d{8})?$)", model) is not None


def _route_warning(provider: str, model: str) -> str | None:
    """Claude on the wrong route: easy to do, because `--provider` is `openai` unless it is given."""
    if provider == "anthropic" or "claude" not in model:
        return None
    return (f"{model} runs over the OpenAI-compatible route, which can lose its reasoning between steps. "
            "Use --provider anthropic for Claude (HARNESS.md).")


def _anthropic_post(args, body: dict) -> dict:
    """POST /v1/messages."""
    api_key = args.api_key or os.environ.get("ANTHROPIC_API_KEY")
    if not api_key:
        raise SystemExit("modeling_agent_loop: --provider anthropic requires ANTHROPIC_API_KEY or --api-key")
    base = (args.api_base or os.environ.get("ANTHROPIC_BASE_URL") or "https://api.anthropic.com").rstrip("/")
    return _post(f"{base}/v1/messages", lambda: {"x-api-key": api_key, "anthropic-version": "2023-06-01"}, body)


def _max_tokens(args) -> int:
    """The output limit of one reply. Thinking counts toward it, and only tokens that are used cost anything, so it is generous: with
    4000 the thinking could use it up and the text came back empty."""
    return getattr(args, "max_tokens", None) or (64000 if args.provider == "anthropic" else 32768)


def _one_shot(args, system: str, user: str) -> tuple[str, dict]:
    """A single tool-free model call (code review). Returns (text, usage)."""
    if args.provider == "anthropic":
        model = args.review_model or args.model
        data = _anthropic_post(args, {"model": model, "max_tokens": _max_tokens(args), "system": system,
                                      "messages": [{"role": "user", "content": user}]})
        _spend(args, model, data.get("usage") or {})
        text = "".join(b.get("text", "") for b in data.get("content") or [] if b.get("type") == "text")
        return text.strip(), data.get("usage") or {}
    api_base = args.api_base or os.environ.get("DOCMEM_API_BASE")
    if not api_base and os.environ.get("GEMINI_API_KEY"):
        api_base = "https://generativelanguage.googleapis.com/v1beta/openai/"
    if not api_base:
        raise SystemExit("modeling_agent_loop: set --api-base or DOCMEM_API_BASE (or use --provider anthropic)")
    data = _openai_chat_post(
        api_base,
        args.api_key,
        {
            "model": args.review_model or args.model,
            "max_tokens": _max_tokens(args),
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        },
    )
    _spend(args, args.review_model or args.model, _openai_usage(data.get("usage") or {}))
    msg = (data.get("choices") or [{}])[0].get("message") or {}
    return (msg.get("content") or "").strip(), data.get("usage") or {}


RUBRIC = (
    "Before finishing, check the model against this rubric and fix what fails (use `edit_file`):\n"
    "1. Every variant and instance named in the goal or the sources is a part that specializes its class; values that differ per "
    "instance are TBD on the class and redefined on the instance, not redeclared.\n"
    "2. Every limit stated in the passages you read (a maximum, minimum, range or capacity) is a requirement "
    "quoting its sentence, satisfied by the part that realizes it.\n"
    "3. Each value sits on the element the source sentence is about (class vs variant vs instance; assembly vs "
    "component).\n"
    "4. Counts of identical parts are multiplicities (`mult`), not attributes.\n"
    "5. A TBD is used only where the passages you read give no value, and its reason says so.\n"
    "Then call `finish` again, saying in the summary which items you checked and what you changed."
)


def _norm_file(name: str) -> str:
    """`src/modules.rs`, `./modules.rs` -> `modules.rs` (weaker models add the folder)."""
    n = str(name or "").strip().replace("\\", "/")
    while n.startswith(("./", "src/")):
        n = n[2:] if n.startswith("./") else n[4:]
    return n


def _fuzzy_replace(cur: str, old: str, new: str) -> str | None:
    """Replace ``old`` when it matches exactly one window of lines in ``cur`` with each line's leading and
    trailing whitespace ignored (a model that re-indents its copy). None when there is no unique match."""
    want = [l.strip() for l in old.strip("\n").splitlines()]
    want = [l for l in want if l] or [""]
    lines = cur.splitlines(keepends=True)
    keyed = [(i, l.strip()) for i, l in enumerate(lines) if l.strip()]
    hits = []
    for k in range(len(keyed) - len(want) + 1):
        if [t for _, t in keyed[k:k + len(want)]] == want:
            hits.append((keyed[k][0], keyed[k + len(want) - 1][0]))
    if len(hits) != 1 or want == [""]:
        return None
    a, b = hits[0]
    indent = lines[a][: len(lines[a]) - len(lines[a].lstrip())]
    body = new.strip("\n").splitlines()
    if body and not body[0].startswith((" ", "\t")):
        body = [indent + l if l.strip() else l for l in body]
    return "".join(lines[:a]) + "\n".join(body) + ("\n" if body else "") + "".join(lines[b + 1:])


def _attr_value_span(args: str) -> tuple[int, int, str] | None:
    """(start, end, expression) of `default = EXPR` / `value = EXPR` inside an attr's argument text."""
    m = re.search(r"\b(default|value)\s*=\s*", args)
    if not m:
        return None
    i, depth, quote = m.end(), 0, False
    while i < len(args):
        c = args[i]
        if c == '"' and (i == 0 or args[i - 1] != "\\"):
            quote = not quote
        elif not quote and c in "([{":
            depth += 1
        elif not quote and c in ")]}":
            if depth == 0:
                break
            depth -= 1
        elif not quote and c == "," and depth == 0:
            break
        i += 1
    return m.start(), i, args[m.end():i].strip()


_CHECK_ISSUE = re.compile(r"^\d+\. \[[^\]]+\]", re.M)


def _only_values_tell_apart(check_text: str) -> int:
    """The number of check issues when every one is lint PL008 (products with the same parts and attribute
    values), else 0. In the skeleton phase values are TBDs, so products that share all their hardware and differ
    only by values (a destination, a count) are always identical: PL008 there cannot be fixed until the fill phase."""
    lines = [ln for ln in check_text.splitlines() if _CHECK_ISSUE.match(ln)]
    if not lines or "stage `lint`" not in check_text:
        return 0
    return len(lines) if all("[PL008]" in ln for ln in lines) else 0


def _skeletonize(code: str) -> tuple[str, list[str]]:
    """Turn the values of numeric attributes (`unit =` or `dimensionless`) into skeleton TBDs that keep the
    value text, so a skeleton written with values is accepted. Returns the new code and what was turned."""
    turned: list[str] = []

    def fix(m: re.Match) -> str:
        args = m.group(1)
        if "tbd_value" in args or not re.search(r"\bunit\s*=|\bdimensionless\b", args):
            return m.group(0)
        span = _attr_value_span(args)
        if not span:
            return m.group(0)
        a, b, expr = span
        turned.append(expr)
        tbd = 'tbd_value = "skeleton: value ' + expr.replace('"', "'") + '"'
        return "#[sysml::attr(" + args[:a] + tbd + args[b:] + ")]"

    return re.sub(r"#\[sysml::attr\(((?:[^()\]]|\([^()]*\))*)\)\]", fix, code), turned


def _rubric(product_line: bool) -> str:
    """The rubric, with the layering items for a product line before its closing line."""
    if not product_line:
        return RUBRIC
    body, _, tail = RUBRIC.rpartition("\nThen call")
    return body + "\n" + PRODUCT_LINE_RUBRIC.rstrip("\n") + "\nThen call" + tail


def _product_parts(code: str) -> list[str]:
    """Part usages declared in a products file (a product may only select features and adapt)."""
    return re.findall(r"#\[sysml::part[^\]]*\]\s*(?:///[^\n]*\n\s*)*pub\s+(\w+)\s*:", code)


def _cargo_cache_dir(rsysdsl_repo: Path, base: str) -> Path | None:
    """Where a pre-built target directory for model crates of this rsysdsl checkout and compiler is kept.
    Dependencies (rsysdsl's crates and their crates.io deps) are the same for every model crate, so a new
    crate that starts from a copy compiles only itself (measured: 47 s cold vs 6 s from the copy)."""
    if base == "off":
        return None
    def out(cmd, cwd=None):
        try:
            return subprocess.run(cmd, cwd=cwd, text=True, capture_output=True, timeout=30).stdout.strip()
        except Exception:
            return ""
    key = hashlib.sha256("|".join([str(rsysdsl_repo.resolve()), out(["git", "rev-parse", "HEAD"], cwd=rsysdsl_repo),
                                   out(["rustc", "-V"])]).encode()).hexdigest()[:16]
    root = Path(base) if base != "auto" else Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "rsysdsl" / "model-target"
    return root / key


def _cargo_cache_restore(cache: Path | None, crate_dir: Path) -> bool:
    """Copy the cached target dir into a crate that has none. Modification times are kept (copy2):
    cargo's fingerprints compare them, and a copy with new times rebuilds everything."""
    target = crate_dir / "target"
    if cache is None or not (cache / "target").is_dir() or target.exists():
        return False
    shutil.copytree(cache / "target", target, symlinks=True, copy_function=shutil.copy2)
    return True


def _cargo_cache_store(cache: Path | None, crate_dir: Path) -> bool:
    """Keep this crate's built target dir for the next crate (once per key; atomic rename)."""
    if cache is None or (cache / "target").is_dir() or not (crate_dir / "target" / "debug").is_dir():
        return False
    cache.mkdir(parents=True, exist_ok=True)
    tmp = cache / f"target.tmp-{os.getpid()}"
    shutil.rmtree(tmp, ignore_errors=True)
    shutil.copytree(crate_dir / "target", tmp, symlinks=True, copy_function=shutil.copy2)
    try:
        tmp.rename(cache / "target")
    except OSError:  # another run stored it first
        shutil.rmtree(tmp, ignore_errors=True)
    return True


def _rsysdsl_skill(repo: Path) -> str:
    p = repo / ".agents" / "skills" / "rsysdsl-modeling" / "MINI_SKILL.md"
    return p.read_text(encoding="utf-8") if p.exists() else ""


def _rsysdsl_reference(repo: Path, topic: str) -> str:
    """One topic page of the guide (`topics/<topic>.md`), or one section of REFERENCE.md."""
    skill = repo / ".agents" / "skills" / "rsysdsl-modeling"
    pages = {p.stem: p for p in sorted((skill / "topics").glob("*.md"))}
    want = Path((topic or "").strip().lower().strip("`")).name.removesuffix(".md")
    if want in pages:
        return pages[want].read_text(encoding="utf-8").strip()
    p = skill / "references" / "REFERENCE.md"
    if not p.exists():
        return f"ERROR: {p} not found"
    text = p.read_text(encoding="utf-8")
    sections = {m.group(1).strip().lower(): m for m in re.finditer(r"^## (.+)$", text, re.M)}
    if want not in sections:
        return f"Unknown topic `{topic}`. Topics: {', '.join([*pages, *sections])}"
    m = sections[want]
    nxt = [o.start() for o in sections.values() if o.start() > m.start()]
    return text[m.start(): min(nxt) if nxt else len(text)].strip()


_NORM = lambda t: re.sub(r"\s+", " ", t.replace("\u2019", "'").replace("\u201c", '"').replace("\u201d", '"')).strip().lower()


def _grounding_issues(code: str, seen_paths: set[str], read_text: str) -> list[str]:
    """Source lines whose section path was never printed by docmem in this run, or whose quote is
    not in the passages read in this run."""
    import difflib

    issues: list[str] = []
    norm_read = _NORM(read_text)
    norm_read_nc = re.sub(r"(?<=\d),(?=\d)", "", norm_read)
    for m in re.finditer(r'Source:\s*(.+?)\s*\(line\s*(\d+)\)(?::\s*\\?"(.+?)\\?")?', code):
        path, quote = m.group(1).strip(), m.group(3)
        if path not in seen_paths:
            close = difflib.get_close_matches(path, list(seen_paths), n=1, cutoff=0.6)
            hint = f" Did you mean `{close[0]}`?" if close else " Use the path exactly as `find`/`read` printed it."
            issues.append(f"Source path `{path}` was not printed by docmem in this run.{hint}")
        if quote and len(quote) >= 8:
            frags = [f for f in re.split(r"\s*(?:\.\.\.|\u2026)\s*", _NORM(quote)) if len(f) >= 6]
            if frags and not all(f in norm_read or re.sub(r"(?<=\d),(?=\d)", "", f) in norm_read_nc for f in frags):
                issues.append(f"Quote not found in the passages you read: \"{quote[:90]}\" (cite the exact words, or re-read the passage).")
    return list(dict.fromkeys(issues))


def _exclude_terms(exclude_note: str) -> list[str]:
    """Distinctive terms of an exclusion note ("Exclude Type II, Type IX, Walter.") for path filtering."""
    body = re.sub(r"(?i)^\s*exclude\s*", "", exclude_note or "")
    return [t for t in (x.strip(" .;").lower() for x in re.split(r"[,;/]| and ", body)) if len(t) >= 4]


def _relevant_sections(sections: list[dict], exclude_note: str) -> list[dict]:
    """Sections worth a modeller's look: they state a number, and their path names no excluded topic."""
    terms = _exclude_terms(exclude_note)
    keep = []
    for sec in sections:
        path = str(sec.get("path") or "").lower()
        if not re.search(r"\d", sec.get("text") or ""):
            continue
        if any(re.search(r"(?<![\w])" + re.escape(t) + r"(?![\w])", path) for t in terms):
            continue
        keep.append(sec)
    return keep


# One goal wording for every corpus: only the product name changes (`--product`). Its own words are not
# search terms; neither are common English function words.
GOAL_TEMPLATE = (
    "Model {product} as a product line from the sources in the scope: the shared component definitions, the "
    "variants and the individual units or builds the sources name, each specializing what it is built from; "
    "counts of identical parts as multiplicities; the quantitative attributes the sources state, each with its "
    "source; the main interfaces; and the requirements or limits the sources state. Use a TBD with a reason "
    "where the sources give no value."
)
_STOP_WORDS = set(
    "a an the and or of to in on at by for from with as is are be was were it its this that these those which what "
    "when where who how than then into onto each every any all some only also just very more most such same other "
    "their them they there here not no yes can could should would will shall may might must do does did have has had "
    "include including incl e.g. etc via per about over under between".split())
_GOAL_STOP = _STOP_WORDS | {w.lower() for w in re.findall(r"[A-Za-z]+", GOAL_TEMPLATE)}

# A number followed by a unit token (SI symbols with prefixes, common derived and non-SI units, unit words):
# measures sections by how many stated measurements they hold, whatever the domain.
_UNIT_TOKENS = (
    r"(?:[pnuµmckgt]|da|h)?(?:m|g|s|a|k|mol|cd|hz|n|pa|j|w|c|v|f|ohm|Ω|wb|h|lm|lx|wh|ah|ev|b|bit|bps|b/s|db|dbm|dbi|l)"
    r"|t|rpm|°c|°f|°|%|min|bar|psi|atm|mph|kn|knots|nmi|mi|ft|feet|inch|inches|lb|lbs|lbf|oz|gal|hp|bhp|ps"
    r"|tons|tonnes|metres|meters|kilometres|kilometers|seconds|minutes|hours|days|degrees|volts|watts|amps|hertz"
    r"|u|kg/s|m/s|km/s|km/h|m/s2|m/s\^2|n·m|n\*m|nm|w/kg|wh/kg"
)
_UNIT_NUM = re.compile(r"\d+(?:[.,]\d+)?\s*(?:" + _UNIT_TOKENS + r")(?![\w])")


def _goal_terms(goal: str) -> list[str]:
    toks = re.findall(r"[A-Za-z0-9][A-Za-z0-9\-/.]*[A-Za-z0-9]", goal or "")
    return sorted({t.lower() for t in toks if t.lower() not in _GOAL_STOP and (len(t) >= 4 or re.search(r"\d", t))})


def _rank_sections(sections: list[dict], goal: str) -> list[dict]:
    """Most goal-relevant first: goal terms in the path and text (rarer terms weigh more), plus stated measurements."""
    import math

    terms = _goal_terms(goal)
    texts = [(str(s.get("path") or "").lower(), (s.get("text") or "").lower()) for s in sections]
    n = max(len(texts), 1)
    idf = {t: math.log(1 + n / (1 + sum(1 for p, x in texts if t in x or t in p))) for t in terms}
    scored = []
    for sec, (p, x) in zip(sections, texts):
        score = sum(idf[t] for t in terms if t in x) + 2 * sum(idf[t] for t in terms if t in p)
        score += 0.5 * min(len(_UNIT_NUM.findall(x)), 10)
        scored.append((score, sec))
    return [sec for _, sec in sorted(scored, key=lambda st: -st[0])]


def _unseen_sections(sections: list[dict], seen_paths: set[str], read_text: str) -> list[dict]:
    """Sections whose path docmem never printed in this run and whose opening text was never read."""
    norm_read = _NORM(read_text)
    out = []
    for sec in sections:
        if sec["path"] in seen_paths:
            continue
        head = _NORM(sec["passages"][0]["text"])[:160]
        if head and head in norm_read:
            continue
        out.append(sec)
    return out


def _variant_label(sec: dict, variants) -> str:
    """`  [variant: X]` when the section's path, document or folder names exactly one variant."""
    if not variants:
        return ""
    from docmem.facts import variant_tag
    tag = variant_tag(variants, section_path=str(sec.get("path") or ""), doc_title=str(sec.get("doc_title") or sec.get("title") or ""),
                      uri=str(sec.get("uri") or ""))
    return f"  [variant: {tag}]" if tag else "  [variant: not named; may be shared]"


def _related_first(wiki, sections: list[dict], reads: dict, unseen: list[dict], read_text: str) -> list[dict]:
    """Coverage order in wiki mode: first the unread sections the `Related:` links of the read sections point to
    (most similar first; the loop follows the links the model did not), then the other unseen sections."""
    linked = _unseen_sections(wiki.related_queue(sections, reads), set(), read_text)
    keys = {(s["path"], s["heading"]) for s in linked}
    return linked + [s for s in unseen if (s["path"], s.get("heading")) not in keys]


def _coverage_batch(unseen: list[dict], max_chars: int, variants=None, label=None) -> tuple[list[dict], str]:
    """The next sections to show (at least one), as text with the exact Source path and line numbers. With
    ``variants`` (from `plan_variants`), each header says which variant the structure ties the section to."""
    shown, parts, used = [], [], 0
    for sec in unseen:
        block = f"### {sec['path']}{label(sec) if label else _variant_label(sec, variants)}\n" + "\n".join(f"(line {p['line']}) {p['text'].strip()}" for p in sec["passages"])
        if shown and used + len(block) > max_chars:
            break
        shown.append(sec)
        parts.append(block[: max_chars] if not parts else block)
        used += len(block)
    return shown, "\n\n".join(parts)


def _build_system_prompt(kb: Path, scope: str, goal: str, exclude_note: str,
                         rsysdsl_repo: Path | None = None, variant_plan: bool = False,
                         variation: bool = False, product_line: bool = False, wiki_root: Path | None = None,
                         wiki_related: bool = False) -> str:
    mini_skill = (wiki_kb.WIKI_GUIDE.replace("@ROOT@", str(wiki_root)) + (wiki_kb.RELATED_PASS if wiki_related else "")
                  if wiki_root else _docmem_mini_skill())
    if rsysdsl_repo is not None:
        mini_skill += "\n\n" + _rsysdsl_skill(rsysdsl_repo)
        if product_line:
            mini_skill += "\n\n" + _rsysdsl_reference(rsysdsl_repo, "product-lines")
    excl = f"\n- **Hard exclusion:** {exclude_note} (never mention excluded variants, even in comments)." if exclude_note else ""
    access = (f"You have `wiki_list`, `wiki_read` and `wiki_grep` to read the knowledge base, a wiki folder at `{wiki_root}`.\n"
              if wiki_root else
              f"You have `run_docmem` to query the knowledge base at `{kb}` (scope: `{scope}`).\n")
    text = (
        "You are an expert Rust + SysML v2 systems engineer authoring an `rsysdsl` model crate.\n"
        f"{access}"
        "Follow `MINI_SKILL.md` strictly:\n\n"
        f"{mini_skill}\n\n"
        "### Modeling Rules (MUST follow)\n"
        + ("" if wiki_root else f"- **Always pass `--db {kb}`** to `run_docmem`, and **`--scope {scope}`** on every `find` call.\n") +
        "- **Verify before modeling:** never cite or model a fact you have not read with `[status: ok]` "
        "(via `read H1 H2 ...` or `next-fact --scope`).\n"
        "- **Preserve the scaffold contract:** keep the exact 4 package names and module names; `src/lib.rs` is fixed.\n"
        "- **Units & counts:** SI units only (`m`, `m/s`, `W`, `s`, `kg`, `Pa`, `N`, `V`, `A`, `Hz`) on `Quantity<f64>` "
        "(convert any non-SI unit the source uses to SI and note the original in `///` doc comments). "
        "Dimensionless numbers (crew size, ratios) use `#[sysml::attr(default = ..., dimensionless)]` on `f64`; a count of "
        "identical parts is a multiplicity on the part usage (`#[sysml::part] pub impeller: [Impeller; 5]`), not an attribute.\n"
        "- **No invented numbers:** if a requirement has no numeric threshold in the source, use `tbd_value = \"...\"`.\n"
        "- **Interfaces & reuse:** with 3+ interfaces, declare an `#[sysml::interface(abstract)]` parent and "
        "`#[sysml::specializes(...)]`. Share common subsystems across variants; do NOT duplicate identical port sets "
        "across sibling concrete parts.\n"
        "- **Provenance:** add `/// Provenance: <doc> › <section>` on every part and `#[sysml::rationale(\"Source: ...\")]` "
        "on every requirement."
        f"{excl}"
        f"{V2_RULES}"
        f"{V3_RULES.replace('@FILES@', ', '.join(f'`src/{f}`' for f in (PRODUCT_LINE_FILES if product_line else PACKAGE_FILES)))}"
        f"{VARIANT_PLAN_RULES if variant_plan and not product_line else ''}"
        f"{PRODUCT_LINE_RULES if product_line else ''}"
        f"{VARIATION_RULES if variation else ''}\n\n"
        f"### Goal\n{goal}\n\n"
        "Loop: research with `run_docmem` -> skeleton via `write_files` until the check passes -> fill with "
        "`edit_file` / `write_files` -> call `finish`."
    )
    return wiki_kb.prompt_rules(text) if wiki_root else text


_RUN_DOCMEM_TOOL = {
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
}

_FINISH_TOOL = {
    "type": "function",
    "function": {
        "name": "finish",
        "description": "Call once `rsysdsl check` and `cargo test` pass (`rc=0`) to finalize the modeling session.",
        "parameters": {
            "type": "object",
            "properties": {"summary": {"type": "string"}},
            "required": ["summary"],
        },
    },
}

_PKG_ENUM = list(PACKAGE_FILES)
TOOLS_OPENAI_V3 = [
    _RUN_DOCMEM_TOOL,
    {
        "type": "function",
        "function": {
            "name": "rsysdsl_reference",
            "description": "Return one page of the rsysdsl guide with a compiling example. Topic pages: structure, power, "
                           "mechanics, communication, requirements, behaviour, simulation, software, safety, "
                           "product-lines, fixes. Short answers: skeleton, override, multiplicity, tbd, source, "
                           "units, requirement, connect, instances, variation.",
            "parameters": {"type": "object", "properties": {"topic": {"type": "string"}}, "required": ["topic"]},
        },
    },
    {
        "type": "function",
        "function": {
            "name": "write_files",
            "description": "Write one or more whole package files (types.rs, requirements.rs, subsystems.rs, context.rs), "
                           "then run `rsysdsl check`. Files not given are left as they are.",
            "parameters": {
                "type": "object",
                "properties": {"files": {"type": "object", "description": "file name -> complete file content",
                                         "additionalProperties": {"type": "string"}}},
                "required": ["files"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "edit_file",
            "description": "Replace `old` with `new` in one package file (`old` must occur exactly once), then run `rsysdsl check`.",
            "parameters": {
                "type": "object",
                "properties": {"file": {"type": "string", "enum": _PKG_ENUM}, "old": {"type": "string"},
                               "new": {"type": "string"}},
                "required": ["file", "old", "new"],
            },
        },
    },
    _FINISH_TOOL,
]

PLAN_VARIANTS_TOOL = {
    "type": "function",
    "function": {
        "name": "plan_variants",
        "description": "Before the skeleton: list the product line's components and which variants have each "
                       "(has / lacks / unstated in the sources), so shared components go on the abstract base.",
        "parameters": {
            "type": "object",
            "properties": {
                "base": {"type": "string", "description": "name of the abstract base all variants specialize"},
                "variants": {"type": "array", "items": {"type": "string"}},
                "rows": {"type": "array", "items": {"type": "object", "properties": {
                    "part": {"type": "string"},
                    "platform": {"type": "boolean",
                                 "description": "the sources describe it as part of the shared platform / common design"},
                    "variants": {"type": "object", "description": "variant -> has | lacks | unstated",
                                 "additionalProperties": {"type": "string", "enum": ["has", "lacks", "unstated"]}},
                    "source": {"type": "string", "description": "the section(s) this comes from"}},
                    "required": ["part", "variants"]}},
            },
            "required": ["base", "variants", "rows"],
        },
    },
}
TOOLS_OPENAI_V3_PLAN = TOOLS_OPENAI_V3[:1] + [PLAN_VARIANTS_TOOL] + TOOLS_OPENAI_V3[1:]

PLAN_PRODUCT_LINE_TOOL = {
    "type": "function",
    "function": {
        "name": "plan_product_line",
        "description": "Before the skeleton: list the products and, per component, which products have it (has / "
                       "lacks / unstated, or a number when the count differs) and how a product adapts it. Returns "
                       "the core, the features and the module variants to write.",
        "parameters": {
            "type": "object",
            "properties": {
                "core": {"type": "string", "description": "name of the product core (what every product has)"},
                "products": {"type": "array", "items": {"type": "string"}},
                "rows": {"type": "array", "items": {"type": "object", "properties": {
                    "part": {"type": "string"},
                    "platform": {"type": "boolean",
                                 "description": "the sources describe it as part of the shared platform / common design"},
                    "products": {"type": "object",
                                 "description": "product -> has | lacks | unstated, or the count it has (e.g. 4)"},
                    "adapted": {"type": "object", "description": "product -> how its version differs "
                                "(e.g. 'MCX-N processor instead of STM32'); only where the sources say so"},
                    "group": {"type": "string", "description": "the sources' own word for the option or package "
                              "this part comes with, if any (e.g. 'attitude control kit')"},
                    "source": {"type": "string", "description": "the section(s) this comes from"}},
                    "required": ["part", "products"]}},
            },
            "required": ["core", "products", "rows"],
        },
    },
}


def _with_files(tools: list[dict], files) -> list[dict]:
    """The same tools with `write_files` / `edit_file` limited to ``files``."""
    out = []
    for t in tools:
        fn = t["function"]
        if fn["name"] == "edit_file":
            t = json.loads(json.dumps(t))
            t["function"]["parameters"]["properties"]["file"]["enum"] = list(files)
        elif fn["name"] == "write_files":
            t = json.loads(json.dumps(t))
            t["function"]["description"] = fn["description"].replace(", ".join(PACKAGE_FILES), ", ".join(files))
            props = t["function"]["parameters"]["properties"]["files"]
            if "properties" in props:
                props["properties"] = {f: {"type": "string"} for f in files}
        out.append(t)
    return out


TOOLS_OPENAI_V3_PL = _with_files(TOOLS_OPENAI_V3[:1] + [PLAN_PRODUCT_LINE_TOOL] + TOOLS_OPENAI_V3[1:],
                                 PRODUCT_LINE_FILES)


def _anthropic_tools(tools: list[dict]) -> list[dict]:
    return [{"name": t["function"]["name"], "description": t["function"]["description"],
             "input_schema": t["function"]["parameters"]} for t in tools]


TOOLS_ANTHROPIC_V3 = _anthropic_tools(TOOLS_OPENAI_V3)
TOOLS_ANTHROPIC_V3_PLAN = _anthropic_tools(TOOLS_OPENAI_V3_PLAN)


def _tools(args, anthropic: bool) -> list[dict]:
    if getattr(args, "kb_mode", "docmem") == "wiki":
        base = _tools_docmem(args, anthropic=False)
        tools = wiki_kb.WIKI_TOOLS + [t for t in base if t["function"]["name"] != "run_docmem"]
        return _anthropic_tools(tools) if anthropic else tools
    return _tools_docmem(args, anthropic)


def _tools_docmem(args, anthropic: bool) -> list[dict]:
    if getattr(args, "product_line", "off") == "on":
        return _anthropic_tools(TOOLS_OPENAI_V3_PL) if anthropic else TOOLS_OPENAI_V3_PL
    plan = getattr(args, "variant_plan", "off") == "on"
    if anthropic:
        return TOOLS_ANTHROPIC_V3_PLAN if plan else TOOLS_ANTHROPIC_V3
    return TOOLS_OPENAI_V3_PLAN if plan else TOOLS_OPENAI_V3


_CROSS_VIEW_INFO_CODES = {
    "unperformed_action",
    "unused_definition",
    "unconnected_port",
}


def _rsysdsl_bin(repo: Path, explicit: str | None = None, env: Mapping[str, str] | None = None) -> str:
    """Pick one `rsysdsl` binary, in this order: `--rsysdsl-bin` (explicit), `$RSYSDSL_BIN`,
    `target/release/rsysdsl`, `target/debug/rsysdsl`, then `rsysdsl` on PATH. Never chosen by mtime."""
    env = os.environ if env is None else env
    chosen = explicit or env.get("RSYSDSL_BIN")
    if chosen:
        exe = shutil.which(chosen)
        if exe is None:
            raise SystemExit(f"modeling_agent_loop: rsysdsl binary not found: {chosen}")
        return exe
    for profile in ("release", "debug"):
        cand = repo / "target" / profile / "rsysdsl"
        if cand.exists():
            return str(cand)
    return "rsysdsl"


def _rsysdsl_cmd(exe: str) -> list[str]:
    """How to run `rsysdsl` from its checkout: the chosen binary, or through cargo when there is none yet."""
    return [exe] if shutil.which(exe) else ["cargo", "run", "-q", "--bin", "rsysdsl", "--"]


def _actionable_review_findings(report: dict) -> list[dict]:
    """Return the error and warning findings. Info findings never gate `finish` (see `_info_review_findings`)."""
    out = []
    for f in report.get("findings") or []:
        if str(f.get("severity", "")).lower() in ("error", "warning"):
            out.append(f)
    return out


def _info_review_findings(report: dict) -> list[dict]:
    """Cross-view info findings: shown to the agent 'for information', never blocking."""
    return [f for f in (report.get("findings") or [])
            if str(f.get("severity", "")).lower() == "info" and str(f.get("code", "")) in _CROSS_VIEW_INFO_CODES]


def _review_findings_text(findings: list[dict]) -> str:
    """One line per finding: severity, code, element, message."""
    return "\n".join(f"- [{f.get('severity', '')}] {f.get('code', '')} ({f.get('element', '')}): {f.get('message', '')}"
                     for f in findings)


def _should_block_finish_on_review(actionable: list[dict], dossier_tries: int, max_non_error_tries: int = 2,
                                   error_tries: int = 0, max_error_tries: int = 4) -> tuple[bool, str]:
    """Errors block `finish` for at most `max_error_tries` rounds; warnings for at most `max_non_error_tries`.
    Returns (False, "unresolved_review_errors") once the error rounds are used up."""
    if not actionable:
        return False, ""
    if any(str(f.get("severity", "")).lower() == "error" for f in actionable):
        if error_tries < max_error_tries:
            return True, f"blocking errors {error_tries + 1}/{max_error_tries}"
        return False, "unresolved_review_errors"
    if dossier_tries < max_non_error_tries:
        return True, f"round {dossier_tries + 1}/{max_non_error_tries}"
    return False, ""


def _run_review_dossier(crate_dir: Path, crate_name: str, rsysdsl_repo: Path, rbin: str, env: dict,
                        log_ev) -> tuple[dict, str]:
    """Re-emit the crate's `.sysml` (always, so it cannot be stale), then run `rsysdsl review` (JSON; Markdown
    only if actionable). Raises RuntimeError when the emit or the review cannot produce a report."""
    t0 = time.perf_counter()
    sysml_out = crate_dir / "target" / f"{crate_name}.sysml"
    sysml_out.parent.mkdir(parents=True, exist_ok=True)
    sysml_out.unlink(missing_ok=True)
    emit_bin = "emit-" + crate_name.replace("_", "-")
    em = subprocess.run(
        ["cargo", "run", "-q", "--manifest-path", str(crate_dir / "Cargo.toml"),
         "--bin", emit_bin, "--", "-o", str(sysml_out), "--omit-std"],
        cwd=str(rsysdsl_repo), env=env, text=True, capture_output=True, timeout=180,
    )
    if em.returncode != 0 or not sysml_out.exists():
        err = (em.stderr or em.stdout or "emit failed")[-1000:]
        raise RuntimeError(f"emit failed before review (rc={em.returncode}): {err}")
    pj = subprocess.run(
        [rbin, "review", "--files", str(sysml_out), "--stdlib", "--format", "json"],
        cwd=str(rsysdsl_repo), env=env, text=True, capture_output=True, timeout=120,
    )
    try:
        report = json.loads(pj.stdout)
    except Exception as exc:
        err = (pj.stderr or pj.stdout or str(exc))[-1000:]
        raise RuntimeError(f"rsysdsl review failed (bin={rbin}, rc={pj.returncode}): {err}") from exc
    actionable = _actionable_review_findings(report)
    rev_md = ""
    if actionable:
        pm = subprocess.run(
            [rbin, "review", "--files", str(sysml_out), "--stdlib", "--format", "markdown"],
            cwd=str(rsysdsl_repo), env=env, text=True, capture_output=True, timeout=120,
        )
        rev_md = (pm.stdout or "").strip()
    dt = round(time.perf_counter() - t0, 2)
    summary = (report or {}).get("summary") or {}
    log_ev({
        "tool": "rsysdsl_review",
        "verdict": summary.get("verdict"),
        "errors": summary.get("errors"),
        "warnings": summary.get("warnings"),
        "infos": summary.get("infos"),
        "actionable": len(actionable),
        "seconds": dt,
    })
    print(f"  [review] rsysdsl review verdict={summary.get('verdict')} actionable={len(actionable)} ({dt}s)",
          flush=True)
    return report, rev_md


def _review_gate_step(run_review, state: dict, cur_hash: str, max_error_rounds: int, log_ev) -> str | None:
    """The `finish` cross-view review gate. Returns the message that blocks `finish`, or None when `finish`
    may proceed (then `state["reviewed_code_hash"]` is set to `cur_hash`). `run_review` is the dossier runner."""
    try:
        report, rev_md = run_review()
    except (RuntimeError, OSError, subprocess.SubprocessError) as exc:
        err = str(exc)[-1000:]
        # Own counter: fix rounds already spent on findings must not use up the retries of a review that failed.
        state["review_fail_tries"] = state.get("review_fail_tries", 0) + 1
        tries = state["review_fail_tries"]
        log_ev({"tool": "rsysdsl_review", "error": err, "try": tries})
        print(f"  [review] rsysdsl review could not run (try {tries}): {err[-200:]}", flush=True)
        if tries <= 2:  # two blocked tries, like the warning cap; then finish is allowed
            return ("Not finished: the `rsysdsl review` step could not run, so the cross-view review did not happen.\n"
                    f"Error (tail):\n{err[-1000:]}\nCall `finish` again to retry it. If it fails again, it is skipped.")
        log_ev({"tool": "finish_gate", "status": "review_unavailable", "error": err[-500:]})
        print("  [review] WARNING: rsysdsl review unavailable after 2 tries; finish allowed without it", flush=True)
        return None

    actionable = _actionable_review_findings(report) if report else []
    info = _info_review_findings(report) if report else []
    block, reason = _should_block_finish_on_review(
        actionable, state["dossier_tries"], error_tries=state["error_tries"], max_error_tries=max_error_rounds)
    if block:
        state["dossier_tries"] += 1
        if any(str(f.get("severity", "")).lower() == "error" for f in actionable):
            state["error_tries"] += 1
        body = rev_md
        if not body:
            body = _review_findings_text(actionable)
            log_ev({"tool": "rsysdsl_review", "status": "empty_markdown_blocked_from_json", "actionable": len(actionable)})
        print(f"  [review] rsysdsl review found {len(actionable)} actionable finding(s) ({reason})", flush=True)
        msg = ("Not finished: `rsysdsl review` found actionable findings. "
               "Fix each finding using its `fix:` hint (`edit_file` / `write_files`, keep `rsysdsl check` "
               "passing and keep every `/// Source:` line with its value), then call `finish` again.\n\n" + body)
        if info:
            msg += "\n\nFor information (not blocking):\n" + _review_findings_text(info)
        return msg

    rows = [{"code": f.get("code"), "severity": f.get("severity"), "element": f.get("element")} for f in actionable]
    if reason == "unresolved_review_errors":
        log_ev({"tool": "finish_gate", "status": "unresolved_review_errors", "findings": rows})
        print(f"  [review] WARNING: {len(actionable)} review finding(s) still unresolved after the error rounds; "
              "finish allowed", flush=True)
    elif actionable:
        log_ev({"tool": "finish_gate", "status": "residual", "findings": rows})
    state["reviewed_code_hash"] = cur_hash
    return None


def _structural_review(lib: str) -> list[str]:
    """Static check for requirement rationales missing a section path (missing sources and orphan
    part defs are checked by `rustc` `require_source` and `rsysdsl lint`)."""
    issues: list[str] = []
    for m in re.finditer(r'rationale\("([^"]*)"\)', lib):
        if "›" not in m.group(1):
            issues.append(f"requirement rationale without a section path: {m.group(1)[:80]}")
    return issues


def _extract_rust(raw: str) -> str:
    m = re.search(r"```rust\s*\n(.*?)```", raw, re.S) or re.search(r"```\s*\n(.*?)```", raw, re.S)
    if m:
        return m.group(1).strip() + "\n"
    txt = re.sub(r"^```(?:rust)?\s*\n", "", raw.strip())
    txt = re.sub(r"\n```\s*$", "", txt)
    return txt.strip() + "\n"


# What the code says to the model, the same on both routes.
_NUDGE = ("You replied without a tool call, so nothing happened. Only tool calls act. If the model is done, "
          "call `finish` (for a coverage list with nothing in scope, `finish` again is the right answer); "
          "otherwise continue with `edit_file` / `write_files`.")
_LAST_STEPS = ("Only 3 steps left. Make the check pass with what you have, then "
               "call `finish`; put what is missing in its open issues.")
_FILES_AGAIN = ("Context compacted: earlier tool outputs and file contents were shortened. The package files "
                "as they are now:\n\n")


def _cut_note(args, had_call: bool) -> str:
    return (f"Your previous response hit the {_max_tokens(args)}-token output limit"
            + (" and the tool call was cut off" if had_call else " before any tool call")
            + ". Do not draft the code in your reasoning: think briefly, then put the code "
              "directly into `write_files` (or a small `edit_file`).")


def _nudge(args, step: int, log_ev) -> bool:
    """Whether to remind the model to call a tool: twice in a run, then its text is taken as the end."""
    if getattr(args, "_nudges", 0) >= 2:
        print("[agent] Model returned text without tool calls; stopping.", flush=True)
        log_ev({"step": step, "event": "no_tool_call"})
        return False
    args._nudges = getattr(args, "_nudges", 0) + 1
    print("[agent] Model returned text without tool calls; nudging it to call a tool.", flush=True)
    log_ev({"step": step, "event": "nudge"})
    return True


def _openai_call(tools: list[dict], tc: dict) -> tuple[str, dict, str | None]:
    """(tool, arguments, what is wrong) of one tool call. Weaker models get arguments wrong in ways that can be repaired or
    explained; neither should end the run. ``tc`` stays in the conversation, so its arguments are made valid JSON here: some
    servers parse them again with every later request, and would refuse all of them."""
    fn = tc.get("function") or {}
    tc["function"] = fn
    name, raw = fn.get("name") or "", fn.get("arguments")
    try:
        args = raw if isinstance(raw, dict) else json.loads(raw or "{}")
        problem = None if isinstance(args, dict) else "the arguments must be a JSON object"
    except (ValueError, TypeError) as exc:
        args, problem = {}, f"the arguments are not valid JSON ({exc})"
    if problem:
        fn["arguments"] = "{}"
        return name, {}, f"ERROR: nothing was run: {problem}. Call `{name}` again with valid JSON."
    if not isinstance(raw, str) or not raw.strip():
        fn["arguments"] = json.dumps(args)
    schema = next((t["function"]["parameters"] for t in tools if t["function"]["name"] == name), None)
    if schema is None:
        return name, args, f"ERROR: there is no tool `{name}`. Tools: {', '.join(t['function']['name'] for t in tools)}."
    kinds = {"object": dict, "array": list}
    for key, prop in schema.get("properties", {}).items():
        want = kinds.get(prop.get("type"))
        if want is None or key not in args or isinstance(args[key], want):
            continue
        value = args[key]
        if isinstance(value, str):  # an object or a list sent as text
            try:
                value = json.loads(value)
            except ValueError:
                if want is list and (prop.get("items") or {}).get("type") == "string":
                    value = [value]
        if not isinstance(value, want):
            return name, args, f"ERROR: nothing was run: `{key}` of `{name}` must be a JSON {prop['type']}."
        args[key] = value
    return name, args, None


def _compact_openai(messages: list[dict], keep_last: int = 8) -> int:
    """`_compact_messages` for the OpenAI format: messages[0] is the system prompt and messages[1] the task."""
    n = 0
    for msg in messages[2:max(2, len(messages) - keep_last)]:
        text = msg.get("content")
        limit = {"tool": 400, "user": 2000}.get(msg.get("role"))
        if limit and isinstance(text, str) and len(text) > limit:
            msg["content"] = text[:200] + "\n" + _STUB
            n += 1
        for tc in msg.get("tool_calls") or []:
            fn = tc["function"]
            if fn.get("name") not in ("write_files", "edit_file") or len(fn["arguments"]) <= 600:
                continue
            args = json.loads(fn["arguments"])  # valid: `_openai_call` has seen to it
            if isinstance(args.get("files"), dict):
                args["files"] = {f: "[file content elided]" for f in args["files"]}
            for k in args.keys() - {"files", "file"}:
                args[k] = str(args[k])[:120] + " [elided]"
            if not isinstance(args.get("files", {}), dict):
                args["files"] = {}
            fn["arguments"] = json.dumps(args)
            n += 1
    return n


def _run_openai_loop(args, system_prompt: str, user_prompt: str, exec_tool, log_ev) -> None:
    """The conversation over an OpenAI-compatible server. Not for Claude: see `_run_anthropic_loop`.

    ``exec_tool(name, arguments)`` returns (done, text) and holds all modeling rules, so this function only carries messages.

    It guards the same things as the Anthropic loop, and two more that matter for local models: arguments that are not what the
    tool expects (`_openai_call`), and strict chat templates. Some templates refuse a user message right after a tool message, so notes
    from the code are added to the last tool result instead."""
    api_base = args.api_base or os.environ.get("DOCMEM_API_BASE")
    if not api_base and os.environ.get("GEMINI_API_KEY"):
        api_base = "https://generativelanguage.googleapis.com/v1beta/openai/"
    if not api_base:
        raise SystemExit("modeling_agent_loop: set --api-base or DOCMEM_API_BASE (or use --provider anthropic)")

    _start_spend(args)
    compacted_at = -COMPACT_EVERY
    files = getattr(args, "_current_files", None)
    tools = _tools(args, anthropic=False)
    # Appending only is a good rule here too: servers reuse their work for an unchanged beginning.
    messages: list[dict] = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_prompt},
    ]
    base_body: dict = {"model": args.model, "max_tokens": _max_tokens(args), "tools": tools}
    if "claude" not in args.model or _takes_temperature(args.model):
        base_body["temperature"] = 0
    if args.reasoning_effort:
        base_body["reasoning_effort"] = args.reasoning_effort

    for step in range(1, args.max_steps + 1):
        args._step = step
        if _cap_reached(args, step, log_ev):
            break
        print(f"[agent] Step {step}/{args.max_steps}: calling {args.model}...", flush=True)
        t0 = time.perf_counter()
        resend = files
        while True:
            try:
                data = _openai_chat_post(api_base, args.api_key, {**base_body, "messages": messages})
                break
            except _ApiError as exc:
                n = 0
                if _too_long(exc.body):
                    # down to 0: in a small window the newest tool result alone can be too much
                    n = next((k for keep in (8, 4, 2, 1, 0) if (k := _compact_openai(messages, keep))), 0)
                if not n:
                    print(f"  [error] {exc}", flush=True)
                    if _too_long(exc.body):
                        print(f"  [hint] prompt and --max-tokens ({_max_tokens(args)}) must fit in the server's context window "
                              "together: lower --max-tokens or give the server a larger window.", flush=True)
                    raise
                if resend and messages[-1]["role"] == "tool":
                    messages[-1]["content"] += "\n\n" + _FILES_AGAIN + resend()
                    resend = None  # once, also when more has to be shortened
                compacted_at = step
                print(f"[agent] Step {step}: prompt over the model's context window; compacted {n} blocks", flush=True)
                log_ev({"step": step, "event": "compacted", "blocks": n, "reason": "context_window"})

        dt = round(time.perf_counter() - t0, 2)
        choice = (data.get("choices") or [{}])[0]
        # The whole message is kept, with fields we do not know (Gemini's thought_signature, a server's reasoning_content).
        msg = choice.get("message") or {}
        tool_calls = msg.get("tool_calls") or []
        raw_usage = data.get("usage") or {}
        usage = _openai_usage(raw_usage)
        _spend(args, args.model, usage)
        tool_names = [(tc.get("function") or {}).get("name", "") for tc in tool_calls]
        shown = {k: raw_usage.get(k) for k in ("prompt_tokens", "completion_tokens")}
        print(f"[agent] Step {step}: {dt}s | tok={shown} | tools={tool_names}", flush=True)
        log_ev({"step": step, "provider": "openai", "model": args.model, "llm_seconds": dt, "usage": shown, "tools": tool_names})
        _transcript(args, {"step": step, "kind": "response", "stop_reason": choice.get("finish_reason"), "content": msg,
                           "usage": raw_usage})

        if choice.get("finish_reason") == "content_filter":
            print("[agent] The server's content filter stopped the reply; stopping.", flush=True)
            log_ev({"step": step, "event": "refusal", "details": "content_filter"})
            break
        msg.setdefault("role", "assistant")
        if not tool_calls:
            msg.pop("tool_calls", None)  # servers refuse an empty list
            msg["content"] = msg.get("content") or "(no reply)"
        messages.append(msg)
        cut = choice.get("finish_reason") == "length"
        if cut:
            # "length" also means that the window was full before the limit was reached. Then room is needed, not brevity.
            written = usage["output_tokens"]
            if 0 < written < _max_tokens(args) and step - compacted_at >= COMPACT_EVERY and (n := _compact_openai(messages, 2)):
                compacted_at = step
                print(f"[agent] Step {step}: reply cut after {written} tokens, the window is full; compacted {n} blocks", flush=True)
                log_ev({"step": step, "event": "compacted", "blocks": n, "reason": "reply_cut"})
            log_ev({"step": step, "event": "max_tokens", "tool_uses": tool_names, "output_tokens": written})
            print(f"[agent] Step {step}: reply cut (--max-tokens {_max_tokens(args)}); asking the model to retry concisely.", flush=True)
        if not tool_calls:
            if not cut and not _nudge(args, step, log_ev):
                break
            messages.append({"role": "user", "content": _cut_note(args, False) if cut else _NUDGE})
            continue

        results = []
        for i, tc in enumerate(tool_calls):
            tc["id"] = tc.get("id") or f"call_{step}_{i}"  # some servers send none, and each result must name its call
            fn, fn_args, problem = _openai_call(tools, tc)
            if cut:  # also a call that looks complete: the model had more to say
                result = _cut_note(args, True)
            elif problem:
                log_ev({"step": step, "event": "bad_tool_call", "tool": fn, "problem": problem[:300]})
                print(f"  [tool] {problem[:200]}", flush=True)
                result = problem
            else:
                done, result = exec_tool(fn, fn_args)
                if done:
                    return
            results.append({"role": "tool", "tool_call_id": tc["id"], "content": result})
        if args.max_steps - step == 3:
            results[-1]["content"] += "\n\n" + _LAST_STEPS
        budget = getattr(args, "context_budget", 0) or 0
        if budget and _prompt_tokens(usage) > budget and step - compacted_at >= COMPACT_EVERY:
            n = _compact_openai(messages)
            if n:
                compacted_at = step
                if files:
                    results[-1]["content"] += "\n\n" + _FILES_AGAIN + files()
                print(f"[agent] Step {step}: prompt {_prompt_tokens(usage)} tokens > {budget}; compacted {n} blocks", flush=True)
                log_ev({"step": step, "event": "compacted", "blocks": n, "prompt_tokens": _prompt_tokens(usage)})
        messages += results
        _transcript(args, {"step": step, "kind": "tool_results", "content": results})
    else:
        print(f"[agent] stopping: all {args.max_steps} steps used without `finish`", flush=True)
        log_ev({"step": args.max_steps, "event": "max_steps"})


def _transcript(args, record: dict) -> None:
    """Full-fidelity trace (prompts, every model response block, every tool result) for offline review."""
    path = getattr(args, "transcript_path", None)
    if path is None:
        return
    with Path(path).open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(record, ensure_ascii=False) + "\n")


def _usage_usd(usage: dict, prices: tuple[float, float, float, float]) -> float:
    """Dollars for one response: input, output, cache write, cache read (prices per million tokens)."""
    return (usage.get("input_tokens", 0) * prices[0] + usage.get("output_tokens", 0) * prices[1]
            + (usage.get("cache_creation_input_tokens") or 0) * prices[2]
            + (usage.get("cache_read_input_tokens") or 0) * prices[3]) / 1e6


def _prompt_tokens(usage: dict) -> int:
    return (usage.get("input_tokens", 0) + (usage.get("cache_creation_input_tokens") or 0)
            + (usage.get("cache_read_input_tokens") or 0))


COMPACT_EVERY = 6  # steps between two compactions: each one costs the model its reasoning and the prompt cache
_STUB = "[earlier output removed to keep the context small; run the tool again if you need it]"


def _compact_messages(messages: list[dict], keep_last: int = 8) -> int:
    """The last resort when a conversation is too big: it costs the model its reasoning and the cache. The caller must call
    `_drop_thinking` after it, because it edits earlier turns.

    Shorten every turn but the first (the task) and the last ``keep_last``: tool results longer than a few
    hundred characters become a stub, and the file contents in earlier `write_files` / `edit_file` calls are
    elided (the current files are sent again after a compaction). Returns how many blocks were shortened."""
    n = 0
    for msg in messages[1:max(1, len(messages) - keep_last)]:
        content = msg.get("content")
        if not isinstance(content, list):
            continue
        for b in content:
            if b.get("type") == "tool_result" and isinstance(b.get("content"), str) and len(b["content"]) > 400:
                b["content"] = b["content"][:200] + "\n" + _STUB
                n += 1
            elif b.get("type") == "text" and msg["role"] == "user" and len(b.get("text", "")) > 2000:
                b["text"] = b["text"][:200] + "\n" + _STUB
                n += 1
            elif b.get("type") == "tool_use" and b.get("name") in ("write_files", "edit_file"):
                inp = b.get("input") or {}
                if isinstance(inp.get("files"), dict) and any(v != "[file content elided]" for v in inp["files"].values()):
                    inp["files"] = {f: "[file content elided]" for f in inp["files"]}
                    n += 1
                for k in ("old", "new"):
                    if isinstance(inp.get(k), str) and len(inp[k]) > 300:
                        inp[k] = inp[k][:120] + " [elided]"
                        n += 1
    return n


def _drop_thinking(messages: list[dict]) -> None:
    """Remove every thinking block. A block is valid only while everything before it is unchanged, so after a compaction
    the API can refuse the ones that are left."""
    for msg in messages:
        if msg["role"] == "assistant" and isinstance(msg.get("content"), list):
            kept = [b for b in msg["content"] if b.get("type") not in ("thinking", "redacted_thinking")]
            msg["content"] = kept or [{"type": "text", "text": "(no reply)"}]


def _token_count(text: str) -> int:
    """Parse a token budget: a number with an optional k/M suffix ("120k", "1.5M", "20M"); "none", "off",
    "uncapped" or 0 mean no budget."""
    t = str(text).strip().lower().replace("_", "")
    if t in ("", "none", "off", "uncapped", "0"):
        return 0
    mult = {"k": 1_000, "m": 1_000_000}.get(t[-1], 1)
    try:
        n = float(t[:-1] if mult > 1 else t) * mult
    except ValueError:
        raise argparse.ArgumentTypeError(f"not a token count: {text!r} (e.g. 120k, 2M, none)")
    if n < 0:
        raise argparse.ArgumentTypeError(f"token count must not be negative: {text!r}")
    return int(n)


def _too_long(err_body: str) -> bool:
    """The API refused the prompt for its length (it is over the model's context window)."""
    t = err_body.lower()
    return "prompt is too long" in t or "maximum context length" in t or "exceed_context_size" in t or ("context" in t and ("too long" in t or "exceed" in t))


def _compact_to_fit(messages: list[dict], files) -> int:
    """After the API refused a prompt as too long: shorten earlier turns, keeping fewer recent ones each time
    until something was shortened, and append the current files to the last user turn. Returns blocks shortened."""
    for keep in (8, 4, 2, 1):
        n = _compact_messages(messages, keep_last=keep)
        if n:
            _drop_thinking(messages)
            last = messages[-1]
            if files and last.get("role") == "user" and isinstance(last.get("content"), list):
                last["content"].append({"type": "text", "text": _FILES_AGAIN + files()})
            return n
    return 0


def _run_anthropic_loop(args, system_prompt: str, user_prompt: str, exec_tool, log_ev) -> None:
    """The conversation over the Anthropic Messages API. This is the route for Claude Haiku.

    The model runs free: it chooses its tools and calls `finish` when it is done. The code only guards: `exec_tool` checks
    every write and decides whether `finish` counts, and this function handles cost, cut replies, refusals and the window.

    What makes it work with Haiku 5.5, and must stay when this is changed:
    - Append only. The model's thinking blocks go back unchanged, and one is valid only while everything before it is unchanged.
      The prompt cache has the same condition, and most of each request is cached.
    - No temperature and no thinking budget: Haiku 5.5 refuses them. `--effort` is the control.
    - A tool call from a cut reply is never run; its input can be half a file."""
    _start_spend(args)
    messages: list[dict] = [{"role": "user", "content": user_prompt}]
    compacted_at = -COMPACT_EVERY
    cache = getattr(args, "cache", "on") == "on"
    # Everything but `messages` stays the same for the whole run, and `messages` only grows (but for a compaction):
    # the prompt cache and the model's thinking blocks both hold only for an unchanged beginning.
    base_body = {
        "model": args.model,
        "max_tokens": _max_tokens(args),
        "system": [{"type": "text", "text": system_prompt, "cache_control": {"type": "ephemeral"}}] if cache else system_prompt,
        "tools": _tools(args, anthropic=True),
    }
    if cache:
        # automatic caching moves the breakpoint to the end of the growing conversation each step
        base_body["cache_control"] = {"type": "ephemeral"}
    if getattr(args, "effort", None):
        # unset, the model uses its own default (medium for Haiku 5.5); Haiku 4.5 refuses the field
        base_body["output_config"] = {"effort": args.effort}
    if getattr(args, "trace_thinking", False):
        # summarized reasoning, so transcript.jsonl shows why each call was made
        base_body["thinking"] = {"type": "adaptive", "display": "summarized"}
    elif _takes_temperature(args.model):
        base_body["temperature"] = 0

    for step in range(1, args.max_steps + 1):
        args._step = step
        if _cap_reached(args, step, log_ev):
            break
        print(f"[agent] Step {step}/{args.max_steps}: calling Anthropic {args.model}...", flush=True)
        t0 = time.perf_counter()
        while True:
            try:
                data = _anthropic_post(args, {**base_body, "messages": messages})
                break
            except _ApiError as exc:
                n = _compact_to_fit(messages, getattr(args, "_current_files", None)) if _too_long(exc.body) else 0
                if not n:
                    print(f"  [error] {exc}", flush=True)
                    raise
                compacted_at = step
                print(f"[agent] Step {step}: prompt over the model's context window; compacted {n} blocks", flush=True)
                log_ev({"step": step, "event": "compacted", "blocks": n, "reason": "context_window"})

        dt = round(time.perf_counter() - t0, 2)
        blocks = data.get("content") or []
        tool_uses = [b for b in blocks if b.get("type") == "tool_use"]
        usage = data.get("usage") or {}
        _spend(args, args.model, usage)
        print(f"[agent] Step {step}: {dt}s | usage={usage} | tools={[b['name'] for b in tool_uses]}", flush=True)
        log_ev({"step": step, "provider": "anthropic", "model": args.model, "llm_seconds": dt, "usage": usage, "tools": [b["name"] for b in tool_uses]})
        _transcript(args, {"step": step, "kind": "response", "stop_reason": data.get("stop_reason"), "content": blocks, "usage": usage})

        if data.get("stop_reason") == "refusal":  # arrives as a normal reply (HTTP 200); asking again would not help
            print("[agent] The model declined the request; stopping.", flush=True)
            log_ev({"step": step, "event": "refusal", "details": data.get("stop_details")})
            break
        # every block as it came, thinking included; the API refuses an empty message
        messages.append({"role": "assistant", "content": blocks or [{"type": "text", "text": "(no reply)"}]})
        cut = data.get("stop_reason") == "max_tokens"
        if cut:
            log_ev({"step": step, "event": "max_tokens", "tool_uses": [b["name"] for b in tool_uses]})
            print(f"[agent] Step {step}: hit max_tokens ({_max_tokens(args)}); asking the model to retry concisely.", flush=True)
            note = _cut_note(args, bool(tool_uses))
            if not tool_uses:
                messages.append({"role": "user", "content": note})
                continue
        if not tool_uses:
            # the model sometimes says what it did, or that it is done, instead of calling `finish`
            if not _nudge(args, step, log_ev):
                break
            messages.append({"role": "user", "content": _NUDGE})
            continue

        # every tool_use needs its tool_result in the very next message, all together, also those that were not run
        tool_results = []
        for b in tool_uses:
            if cut:
                # a tool call cut at max_tokens has a partial input: never execute it
                tool_results.append({"type": "tool_result", "tool_use_id": b["id"], "is_error": True, "content": note})
                continue
            done, result = exec_tool(b["name"], b.get("input") or {})
            if done:
                return
            tool_results.append({"type": "tool_result", "tool_use_id": b["id"], "content": result})
        if args.max_steps - step == 3:
            tool_results.append({"type": "text", "text": _LAST_STEPS})
        budget = getattr(args, "context_budget", 0) or 0
        if budget and _prompt_tokens(usage) > budget and step - compacted_at >= COMPACT_EVERY:
            n = _compact_messages(messages)
            if n:
                _drop_thinking(messages)
                compacted_at = step
            files = getattr(args, "_current_files", None)
            if n and files:
                tool_results.append({"type": "text", "text": _FILES_AGAIN + files()})
            if n:
                print(f"[agent] Step {step}: prompt {_prompt_tokens(usage)} tokens > {budget}; compacted {n} blocks", flush=True)
                log_ev({"step": step, "event": "compacted", "blocks": n, "prompt_tokens": _prompt_tokens(usage)})
        messages.append({"role": "user", "content": tool_results})
        _transcript(args, {"step": step, "kind": "tool_results", "content": tool_results})
    else:
        print(f"[agent] stopping: all {args.max_steps} steps used without `finish`", flush=True)
        log_ev({"step": args.max_steps, "event": "max_steps"})


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description="Closed-loop docmem <-> rsysdsl modeling agent with full tracing.")
    ap.add_argument("--kb", type=Path, required=True, help="path to docmem KB directory")
    ap.add_argument("--scope", required=True, help="named docmem scope (`docmem scope save`)")
    ap.add_argument("--crate-dir", type=Path, required=True, help="target rsysdsl crate directory (scaffolded if absent)")
    ap.add_argument("--crate-name", required=True, help="snake_case crate name for `rsysdsl new`")
    ap.add_argument("--rsysdsl-repo", type=Path, default=None,
                    help="path to the rsysdsl repository (default: $RSYSDSL_REPO, else the checkout this file is in)")
    ap.add_argument("--goal", default=None, help="modeling goal statement (default: GOAL_TEMPLATE with --product)")
    ap.add_argument("--product", default=None, help="product (line) name for the standard goal template, e.g. \"the P-series pumps\"")
    ap.add_argument("--exclude-note", default="", help="optional hard exclusion instruction (e.g. 'Exclude the legacy product family')")
    ap.add_argument("--seed-facts", type=Path, default=None, help="optional JSON file of pre-mined verified facts (`mined_state.json` or `kg.json`)")
    ap.add_argument("--log-dir", type=Path, required=True, help="directory for docmem_trace.jsonl, rsysdsl_trace.jsonl, agent_trace.jsonl")
    ap.add_argument("--provider", choices=("openai", "anthropic"), default="openai", help="anthropic for Claude Haiku and every other Claude; openai (default) for a corporate gateway, Gemini, Ollama "
                         "or another OpenAI-compatible server. See HARNESS.md")
    ap.add_argument("--api-base", default=None, help="API base URL (defaults to DOCMEM_API_BASE or GEMINI/Anthropic default)")
    ap.add_argument("--api-key", default=None, help="API key (defaults to DOCMEM_API_KEY / GEMINI_API_KEY / ANTHROPIC_API_KEY)")
    ap.add_argument("--model", required=True, help="model ID (e.g. claude-haiku-5-5, gpt-6-luna, gemini-flash-latest)")
    ap.add_argument("--reasoning-effort", default=None, help="openai provider: optional reasoning_effort (e.g. low, none); for Claude use --effort")
    ap.add_argument("--effort", choices=("low", "medium", "high", "xhigh", "max"), default=None,
                    help="anthropic provider: how much the model thinks (default: the model's own, medium for Claude Haiku 5.5; "
                         "Claude Haiku 4.5 does not take it)")
    ap.add_argument("--max-tokens", type=int, default=None,
                    help="output limit of one reply, thinking included (default: 64000 for the anthropic provider, else 32768)")
    ap.add_argument("--max-steps", type=int, default=40)
    ap.add_argument("--max-usd", type=float, default=None,
                    help="stop once the run's estimated cost reaches this many dollars")
    ap.add_argument("--prices", default=None,
                    help="$ per million tokens for input, output, cache write, cache read "
                         "(default: the known prices of a Claude model; any other needs this for --max-usd), for --max-usd and progress.jsonl")
    ap.add_argument("--context-budget", type=_token_count, default=0,
                    help="when a prompt exceeds this many tokens (120k, 2M, 20M ...), shorten "
                         "earlier tool outputs and file contents and send the current files again. Default none: "
                         "the conversation grows until the model's context window refuses it, and only then is it "
                         "compacted (and the step retried)")
    ap.add_argument("--cache", choices=("on", "off"), default="on",
                    help="anthropic provider: prompt caching of the system prompt and the growing conversation (default on)")
    ap.add_argument("--coverage", choices=("on", "off"), default="on",
                    help="before finishing, show the model every relevant scope section it has not read (default on)")
    ap.add_argument("--coverage-chars", type=int, default=14000, help="max section text per coverage round")
    ap.add_argument("--coverage-rounds", type=int, default=6, help="max coverage rounds before finish is allowed")
    ap.add_argument("--variant-plan", choices=("on", "off"), default="on",
                    help="before the first skeleton write, the model fills a has/lacks/unstated table per "
                         "variant (`plan_variants`) and gets told which components go on the abstract base (default on)")
    ap.add_argument("--product-line", choices=("on", "off"), default="off",
                    help="model a product line in layers: `rsysdsl new --split --product-line` crate (modules, core, "
                         "features, products), `plan_product_line` before the skeleton, product files without parts, "
                         "coverage sections labelled by layer, layering items in the rubric (default off)")
    ap.add_argument("--variation", choices=("on", "off"), default="off",
                    help="experiment: also state the product line as a SysML variation enum with a "
                         "variation usage in the context (default off)")
    ap.add_argument("--dossier-review", choices=("on", "off"), default="on",
                    help="at finish, emit .sysml and run `rsysdsl review --stdlib` (Model Atlas + fix hints); "
                         "if actionable findings remain, return the dossier to the agent to fix before finishing (default on)")
    ap.add_argument("--max-review-error-rounds", type=int, default=4,
                    help="at finish, error-severity review findings block for at most this many rounds; then finish "
                         "is allowed and the run logs `unresolved_review_errors` (default 4)")
    ap.add_argument("--rsysdsl-bin", default=None,
                    help="rsysdsl binary to use for check and review (default: $RSYSDSL_BIN, else "
                         "<repo>/target/release/rsysdsl, else target/debug, else rsysdsl on PATH)")
    ap.add_argument("--code-review", choices=("on", "off"), default="on",
                    help="at finish, one tool-free model call reviews the package files for reuse and class "
                         "hierarchy (shared parts on bases, specialization, placement); the agent fixes what it finds "
                         "(default on)")
    ap.add_argument("--review-model", default=None, help="model for --code-review (default: --model)")
    ap.add_argument("--cargo-cache", default="auto",
                    help="pre-built target dir for new model crates: auto (~/.cache/rsysdsl/model-target/<rsysdsl "
                         "commit + rustc>), a directory, or off. The first run stores it, later runs start from a "
                         "copy and compile only the model crate")
    ap.add_argument("--trace-thinking", action="store_true",
                    help="Anthropic adaptive-thinking models: request summarized thinking so transcript.jsonl records the reasoning")
    ap.add_argument("--kb-mode", choices=("docmem", "wiki"), default="docmem",
                    help="docmem: the `run_docmem` tool on --kb; wiki: read-only file tools on --wiki-dir "
                         "(a `docmem vault` folder), citations as <file> (line N)")
    ap.add_argument("--wiki-dir", type=Path, default=None, help="the wiki folder for --kb-mode wiki")
    ap.add_argument("--wiki-related", choices=("off", "on"), default="on",
                    help="with --kb-mode wiki: a Related pass in the research steps, and coverage rounds that show "
                         "first the sections the `Related:` links of what was read point to (default on)")
    ap.add_argument("--dry-run", action="store_true", help="print resolved config and system prompt, then exit")
    a = ap.parse_args(argv)
    if a.rsysdsl_repo is None:
        env_repo = os.environ.get("RSYSDSL_REPO")
        a.rsysdsl_repo = Path(env_repo) if env_repo else REPO_ROOT
    if not (a.rsysdsl_repo / "Cargo.toml").exists():
        ap.error(f"--rsysdsl-repo {a.rsysdsl_repo} is not an rsysdsl checkout (set --rsysdsl-repo or RSYSDSL_REPO)")
    if not a.goal:
        if not a.product:
            ap.error("pass --goal or --product")
        a.goal = GOAL_TEMPLATE.format(product=a.product)
    a.rsysdsl_exe = _rsysdsl_bin(a.rsysdsl_repo, a.rsysdsl_bin)
    wiki = None
    if a.kb_mode == "wiki":
        if not a.wiki_dir or not a.wiki_dir.is_dir():
            ap.error("--kb-mode wiki needs --wiki-dir, an existing folder")
        wiki = wiki_kb.Wiki(a.wiki_dir)

    a.log_dir.mkdir(parents=True, exist_ok=True)
    docmem_trace = a.log_dir / "docmem_trace.jsonl"
    rsysdsl_trace = a.log_dir / "rsysdsl_trace.jsonl"
    agent_trace = a.log_dir / "agent_trace.jsonl"

    system_prompt = _build_system_prompt(a.kb, a.scope, a.goal, a.exclude_note, a.rsysdsl_repo,
                                         variant_plan=a.variant_plan == "on", variation=a.variation == "on",
                                         product_line=a.product_line == "on", wiki_root=wiki.root if wiki else None,
                                         wiki_related=a.wiki_related == "on")
    pl = a.product_line == "on"
    files_of = PRODUCT_LINE_FILES if pl else PACKAGE_FILES
    if a.dry_run:
        print(json.dumps({"provider": a.provider, "model": a.model, "kb": str(a.kb), "scope": a.scope, "crate_dir": str(a.crate_dir), "log_dir": str(a.log_dir)}, indent=2))
        print("\n--- SYSTEM PROMPT ---\n" + system_prompt[:1500])
        return

    # 1. Scaffold crate via `rsysdsl new --split` if it does not exist yet
    rsys_env = dict(os.environ)
    rsys_env["RSYSDSL_TRACE"] = "3"
    rsys_env["RSYSDSL_TRACE_LOG"] = str(rsysdsl_trace)
    if not (a.crate_dir / "Cargo.toml").exists():
        print(f"[setup] Scaffolding {a.crate_name} at {a.crate_dir}...", flush=True)
        subprocess.run(
            _rsysdsl_cmd(a.rsysdsl_exe) + ["new", "--dir", str(a.crate_dir), a.crate_name, "--split"]
            + (["--product-line"] if pl else []),
            cwd=str(a.rsysdsl_repo), env=rsys_env, check=True,
        )

    cargo_cache = _cargo_cache_dir(a.rsysdsl_repo, a.cargo_cache)
    if _cargo_cache_restore(cargo_cache, a.crate_dir):
        print(f"[setup] started from the cached dependency build {cargo_cache}", flush=True)

    # 2. Start `rsysdsl/tools/trace_watch.py` on <crate_dir>/src
    watcher = None
    watch_script = a.rsysdsl_repo / "tools" / "trace_watch.py"
    if watch_script.exists():
        watcher = subprocess.Popen(
            [sys.executable, str(watch_script), "--log", str(rsysdsl_trace), "--level", "3", str(a.crate_dir / "src")],
            cwd=str(a.rsysdsl_repo), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

    docmem_bin = _docmem_bin()

    def log_ev(ev: dict) -> None:
        with agent_trace.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(ev, ensure_ascii=False) + "\n")

    log_ev({"tool": "rsysdsl_bin", "path": a.rsysdsl_exe})
    print(f"[setup] rsysdsl binary: {a.rsysdsl_exe}", flush=True)

    state = {"phase": "skeleton", "seen_paths": set(), "read_text": [], "finish_tries": 0, "dossier_tries": 0,
             "error_tries": 0, "rubric_done": False, "coverage_rounds": 0, "relevant": None, "plan": None,
             "review_done": False, "clean_code_hash": None, "reviewed_code_hash": None, "wiki_reads": {}}
    src_dir = a.crate_dir / "src"

    def package_code() -> str:
        return "\n".join((src_dir / f).read_text(encoding="utf-8") for f in files_of if (src_dir / f).exists())

    def code_hash() -> str:
        return hashlib.sha256(package_code().encode("utf-8")).hexdigest()

    def run_checks(run_tests: bool = False) -> tuple[bool, str]:
        """Run `rsysdsl check` first (fast compile + emit + audit + lint with fix hints).
        Only invoke `cargo test` when `run_tests=True` and `rsysdsl check` already passed."""
        t0 = time.perf_counter()
        cur_hash = code_hash()
        if state["clean_code_hash"] == cur_hash:
            chk_rc = 0
            chk_out = "PASS `rsysdsl check` (cached for unchanged files)\n"
        else:
            rcmd = [a.rsysdsl_exe, "check", str(a.crate_dir), "--format", "markdown",
                    "--trace-log", str(a.log_dir / "check_trace.jsonl"), "--trace-level", "2"]
            chk = subprocess.run(rcmd, env=rsys_env, text=True, capture_output=True, timeout=300)
            chk_rc = chk.returncode
            chk_out = chk.stdout + chk.stderr
            if chk_rc == 0:
                state["clean_code_hash"] = cur_hash
        cargo_rc = None
        cargo_out = ""
        if run_tests and chk_rc == 0:
            proc = subprocess.run(
                ["cargo", "test", "--manifest-path", str(a.crate_dir / "Cargo.toml")],
                cwd=str(a.rsysdsl_repo), env=rsys_env, text=True, capture_output=True, timeout=240,
            )
            cargo_rc = proc.returncode
            cargo_out = (proc.stdout or "") + "\n" + (proc.stderr or "")
        dt = round(time.perf_counter() - t0, 2)
        log_ev({"tool": "check", "phase": state["phase"], "check_rc": chk_rc, "cargo_rc": cargo_rc,
                "seconds": dt, "tail": chk_out[-2000:]})
        suffix = f" cargo test rc={cargo_rc}" if cargo_rc is not None else ""
        print(f"  [check] phase={state['phase']} rsysdsl check rc={chk_rc}{suffix} ({dt}s)", flush=True)
        text = f"rsysdsl check rc={chk_rc}\n" + chk_out[-5000:]
        if cargo_rc is not None and cargo_rc != 0:
            text += f"\n\ncargo test rc={cargo_rc}\n" + cargo_out[-3000:]
        ok = chk_rc == 0 and (cargo_rc is None or cargo_rc == 0)
        return ok, text

    def load_scope_sections() -> list[dict]:
        if wiki is not None:
            return wiki.sections()
        proc = subprocess.run([str(docmem_bin), "scope", "--db", str(a.kb), "sections", a.scope],
                              text=True, capture_output=True, timeout=600)
        if proc.returncode != 0:
            log_ev({"tool": "coverage", "error": (proc.stderr or "")[-500:]})
            return []
        return json.loads(proc.stdout).get("sections") or []

    def _snapshot(ok: bool) -> None:
        """Copy the package files after each write and log a progress line (`progress.jsonl`): the run's
        advance over time, to tell a loop (a file state seen before) from a plateau (metrics flat)."""
        state["writes"] = state.get("writes", 0) + 1
        code = package_code()
        h = hashlib.sha256(code.encode("utf-8")).hexdigest()[:12]
        snap = a.log_dir / "snapshots" / f"{state['writes']:04d}"
        snap.mkdir(parents=True, exist_ok=True)
        for f in files_of:
            if (src_dir / f).exists():
                (snap / f).write_text((src_dir / f).read_text(encoding="utf-8"), encoding="utf-8")
        seen = state.setdefault("hashes", {})
        rec = {"write": state["writes"], "step": getattr(a, "_step", None), "usd": round(getattr(a, "_usd", 0.0), 3),
               "phase": state["phase"], "check_ok": ok, "hash": h, "seen_at_write": seen.get(h),
               "valued": len(re.findall(r"sysml::attr\([^)]*\b(default|value)\s*=", code)),
               "tbds": len(re.findall(r"tbd_value\s*=", code)), "sources": code.count("/// Source:"),
               "parts": len(re.findall(r"#\[sysml::part", code)), "chars": len(code),
               "coverage_rounds": state["coverage_rounds"], "seen_paths": len(state["seen_paths"])}
        seen.setdefault(h, state["writes"])
        with (a.log_dir / "progress.jsonl").open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(rec) + "\n")

    def after_write(changed: dict[str, str]) -> str:
        if pl and state["plan"] is None:
            return ("REFUSED: call `plan_product_line` first (the products, and for each component has / lacks / "
                    "unstated or its count per product, and how a product adapts it), then write the four files with "
                    "the placement it returns. Nothing was written.")
        if pl and "products.rs" in changed and _product_parts(changed["products.rs"]):
            return ("REFUSED: `src/products.rs` declares parts (" + ", ".join(_product_parts(changed["products.rs"])) +
                    "). A product is `#[sysml::product(core = .., features(..), adapt(..))] pub struct P {}`: move a "
                    "part only this product has into a feature only it selects, and a different version of a core "
                    "part into a module variant picked with `adapt`. Nothing was written.")
        if not pl and state["phase"] == "skeleton" and a.variant_plan == "on" and state["plan"] is None:
            return ("REFUSED: call `plan_variants` first (base, variants, and for each component has / lacks / unstated "
                    "per variant), then write the skeleton with the placement it returns. Nothing was written.")
        note = ""
        if state["phase"] == "skeleton":
            turned_all = []
            for f in list(changed):
                changed[f], turned = _skeletonize(changed[f])
                turned_all += turned
            if turned_all:
                note = (f"\n\nNOTE (skeleton phase): {len(turned_all)} attribute value(s) became "
                        "`tbd_value = \"skeleton: value ...\"` (the value text is kept there); put them back with their "
                        "`/// Source:` lines in the fill phase.")
                log_ev({"event": "skeletonized", "count": len(turned_all)})
            valued = [f for f, c in changed.items() if re.search(r"sysml::attr\([^)]*\b(default|value)\s*=", c)]
            if valued:
                lines = [f"{f}:{i}: {l.strip()}" for f in valued for i, l in enumerate(changed[f].splitlines(), 1)
                         if re.search(r"sysml::attr\([^)]*\b(default|value)\s*=", l)]
                return ("REFUSED (skeleton phase): these attributes state values (`default =` / `value =`) that "
                        "cannot be a TBD here (an enum, a flag or a string):\n- " + "\n- ".join(lines[:12]) +
                        "\nRemove the value for now (an enum or flag needs its `Default` in the skeleton: drop the "
                        "`default =`); values come in the fill phase. Nothing was written.")
        for f, c in changed.items():
            (src_dir / f).write_text(c if c.endswith("\n") else c + "\n", encoding="utf-8")
        state["clean_code_hash"] = None
        state["reviewed_code_hash"] = None
        ok, text = run_checks(run_tests=False)
        text += note
        _snapshot(ok)
        pl008 = 0 if ok or state["phase"] != "skeleton" else _only_values_tell_apart(text)
        if pl008:
            log_ev({"event": "skeleton_accepted_with_pl008", "count": pl008})
            text += (f"\n\nThe {pl008} PL008 warning(s) above are about products that differ only by values, which the "
                     "skeleton cannot hold. The skeleton is accepted with them; in the fill phase give each such product "
                     "the attribute values that tell it apart (its own `#[sysml::attr]`, e.g. a destination enum with "
                     "its `default`, or a count), with sources. The check reports PL008 until they differ, and "
                     "`finish` needs a clean check.")
        if (ok or pl008) and state["phase"] == "skeleton":
            if _cargo_cache_store(cargo_cache, a.crate_dir):
                log_ev({"event": "cargo_cache_stored", "dir": str(cargo_cache)})
            state["phase"] = "fill"
            log_ev({"event": "skeleton_accepted"})
            text += ("\n\nSKELETON ACCEPTED: the architecture compiles and passes the strict audit and lint. "
                     "Fill phase now: replace the `tbd_value = \"skeleton: ...\"` attributes with values and their "
                     "`/// Source:` lines, one package at a time (`edit_file` for small changes). Keep a TBD with a real "
                     "reason where the sources give no value.")
        elif ok and state["phase"] == "fill":
            issues = _grounding_issues(package_code(), state["seen_paths"], "\n".join(state["read_text"]))
            log_ev({"tool": "grounding", "issues": issues})
            if issues:
                text += "\n\nSOURCE CHECK (fix these):\n- " + "\n- ".join(issues[:20])
        return text
    # unique per invocation: a rerun into the same log dir must not inherit "(already read)" marks
    session_name = f"{a.log_dir.name}-{int(time.time())}"

    def coverage_label(sec: dict) -> str:
        head = f"  § {sec['heading']}" if wiki is not None and sec.get("heading") else ""
        if sec.get("via"):
            head += f"  [Related from {sec['via'][0]} ({sec['via'][1]:.2f})]"
        return head + (_layer_label(sec, state["plan"]) if pl else "" if wiki is not None else
                       _variant_label(sec, (state["plan"] or {}).get("variants") or None))

    def wiki_tool(name: str, fn_args: dict) -> str:
        t0 = time.perf_counter()
        if name == "wiki_list":
            out = wiki.list(str(fn_args.get("path") or ""))
        elif name == "wiki_read":
            out, rel, lines = wiki.read(str(fn_args.get("path") or ""), fn_args.get("start"), fn_args.get("end"))
            if rel:
                state["seen_paths"].add(rel)
                state["read_text"].append("\n".join(lines))
                m = re.search(r"\(lines (\d+)-(\d+) of", out.splitlines()[0])
                if m:
                    state["wiki_reads"].setdefault(rel, []).append((int(m.group(1)), int(m.group(2))))
        else:
            out, hits = wiki.grep(str(fn_args.get("pattern") or ""), str(fn_args.get("path") or ""))
            for rel, line in hits:
                state["seen_paths"].add(rel)
                state["read_text"].append(line)
            for m in re.finditer(r"^(.+?):(\d+): ", out, re.M):
                state["wiki_reads"].setdefault(m.group(1), []).append((int(m.group(2)), int(m.group(2))))
        dt = round(time.perf_counter() - t0, 3)
        log_ev({"tool": name, "args": fn_args, "seconds": dt, "out_chars": len(out)})
        with docmem_trace.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps({"tool": name, "args": fn_args, "seconds": dt, "out_chars": len(out)}) + "\n")
        print(f"  [wiki] {name} {json.dumps(fn_args, ensure_ascii=False)[:120]} ({len(out)} chars)", flush=True)
        return out

    def exec_tool(name: str, fn_args: dict) -> tuple[bool, str]:
        if wiki is not None and name in wiki_kb.WIKI_TOOL_NAMES:
            return False, wiki_tool(name, fn_args)
        if name == "run_docmem":
            env = dict(os.environ)
            env["DOCMEM_TRACE"] = "3"
            env["DOCMEM_TRACE_LOG"] = str(docmem_trace)
            dargs = [str(x) for x in (fn_args.get("args") or [])]
            if len(dargs) == 1 and " " in dargs[0]:
                import shlex
                dargs = shlex.split(dargs[0])
            if dargs and dargs[0] == "docmem":
                dargs = dargs[1:]
            if dargs and dargs[0] in ("find", "read", "trace", "outline") and "--session" not in dargs:
                # fresh handle/read-tracking session per run: no "(already read)" carry-over from earlier runs
                dargs = [dargs[0], "--session", session_name] + dargs[1:]
            cmd = [str(docmem_bin)] + dargs
            t0 = time.perf_counter()
            limit = float(os.environ.get("DOCMEM_TOOL_TIMEOUT", "120"))
            try:
                proc = subprocess.run(cmd, env=env, text=True, capture_output=True, timeout=limit)
            except subprocess.TimeoutExpired:
                dt = round(time.perf_counter() - t0, 2)
                log_ev({"tool": "run_docmem", "args": fn_args.get("args"), "rc": "timeout", "seconds": dt, "out_chars": 0})
                print(f"  [docmem] {' '.join(cmd[1:])} -> TIMEOUT after {limit:.0f}s", flush=True)
                return False, f"ERROR: docmem command timed out after {limit:.0f}s (no output). Use find/read instead."
            dt = round(time.perf_counter() - t0, 2)
            out = (proc.stdout or "") + ("\nSTDERR:\n" + proc.stderr if proc.stderr else "")
            log_ev({"tool": "run_docmem", "args": fn_args.get("args"), "rc": proc.returncode, "seconds": dt, "out_chars": len(out)})
            for m in re.finditer(r"^(?:Source:|\s*H\d+\s+\[[^\]]*\])\s+(.+?) \(line \d+\)", out, re.M):
                state["seen_paths"].add(m.group(1).strip())
            if dargs and dargs[0] in ("read", "next-fact", "trace"):
                state["read_text"].append(proc.stdout or "")
            print(f"  [docmem] {' '.join(cmd[1:])} -> rc={proc.returncode} ({dt}s)", flush=True)
            cap = int(os.environ.get("DOCMEM_TOOL_OUTPUT_CHARS", "24000"))
            if len(out) <= cap:
                return False, out
            shown = out[:cap]
            wanted = [x for x in dargs if re.fullmatch(r"H\d+", x)]
            full = set(re.findall(r"=== (H\d+) \[", shown[: shown.rfind("=== H")] if "=== H" in shown else ""))
            cut = [h for h in wanted if h not in full]
            shown += (f"\n\n[TRUNCATED at {cap} chars of {len(out)}. Not shown in full: {' '.join(cut) or 'tail of output'}. "
                      "Re-read those handles in a separate call.]")
            return False, shown

        if name == "plan_variants":
            text, plan = _plan_variants(fn_args)
            state["plan"] = plan
            log_ev({"tool": "plan_variants", "input": fn_args, "placement": plan.get("placement")})
            print(f"  [plan] {sum(1 for v in plan['placement'].values() if v == 'base')} on base, "
                  f"{len(plan['placement'])} rows", flush=True)
            return False, text

        if name == "plan_product_line":
            text, plan = _plan_product_line(fn_args)
            if plan.get("error"):
                log_ev({"tool": "plan_product_line", "error": plan["error"]})
                print(f"  [plan] refused: {plan['error'][:80]}", flush=True)
                return False, text
            state["plan"] = plan
            log_ev({"tool": "plan_product_line", "input": fn_args, "placement": plan.get("placement"),
                    "features": plan.get("features"), "variants": plan.get("variants")})
            print(f"  [plan] core {len(plan['core'])}, features {len(plan['features'])}, "
                  f"variants {len(plan['variants'])}", flush=True)
            return False, text

        if name == "rsysdsl_reference":
            out = _rsysdsl_reference(a.rsysdsl_repo, str(fn_args.get("topic", "")))
            log_ev({"tool": "rsysdsl_reference", "topic": fn_args.get("topic"), "out_chars": len(out)})
            return False, out

        if name == "write_files":
            files = {_norm_file(f): c for f, c in (fn_args.get("files") or {}).items()}
            bad = [f for f in files if f not in files_of]
            if bad or not files:
                return False, f"ERROR: write_files takes only {', '.join(files_of)} (got {', '.join(bad) or 'nothing'})."
            changed = {f: _extract_rust(str(c)) for f, c in files.items()}
            log_ev({"tool": "write_files", "files": {f: len(c) for f, c in changed.items()}})
            return False, after_write(changed)

        if name == "edit_file":
            f = _norm_file(str(fn_args.get("file", "")))
            if f not in files_of:
                return False, f"ERROR: edit_file takes one of {', '.join(files_of)}."
            cur = (src_dir / f).read_text(encoding="utf-8")
            old, new = str(fn_args.get("old", "")), str(fn_args.get("new", ""))
            n = cur.count(old) if old else 0
            fuzzy = _fuzzy_replace(cur, old, new) if n == 0 and old.strip() else None
            log_ev({"tool": "edit_file", "file": f, "old_chars": len(old), "new_chars": len(new), "matches": n,
                    "fuzzy": fuzzy is not None})
            if fuzzy is not None:
                return False, after_write({f: fuzzy})
            if n != 1:
                return False, (f"ERROR: `old` occurs {n} times in {f}; it must occur exactly once. Copy it exactly "
                               "(whitespace included) and add surrounding lines to make it unique. Nothing was changed.")
            return False, after_write({f: cur.replace(old, new, 1)})

        if name == "finish":
            if state["phase"] == "skeleton":
                return False, "Not finished: the skeleton has not passed the check yet. Fix it with write_files / edit_file."
            # 1. Instant 0ms in-memory structural + grounding check first (no subprocesses if fixes are needed)
            code = package_code()
            issues = _structural_review(code) + _grounding_issues(code, state["seen_paths"], "\n".join(state["read_text"]))
            log_ev({"tool": "finish_review", "issues": issues, "try": state["finish_tries"]})
            if issues and state["finish_tries"] < 2:
                state["finish_tries"] += 1
                print(f"  [review] {len(issues)} issue(s); asking for a revision", flush=True)
                return False, ("Not finished yet. Review found:\n- " + "\n- ".join(issues[:20]) +
                               "\nFix these (keep the check passing), then call `finish` again.")
            # 2. Compile + emit + audit + lint (skipped automatically if code is unchanged since last pass)
            ok, check_text = run_checks(run_tests=False)
            if not ok:
                return False, "Not finished: the check fails.\n" + check_text
            # 3. Unified `rsysdsl review` cross-view gate (skipped if already clean for this exact code hash)
            cur_hash = code_hash()
            if a.dossier_review == "on" and state["reviewed_code_hash"] != cur_hash:
                block_msg = _review_gate_step(
                    lambda: _run_review_dossier(a.crate_dir, a.crate_name, a.rsysdsl_repo, a.rsysdsl_exe,
                                                rsys_env, log_ev),
                    state, cur_hash, a.max_review_error_rounds, log_ev)
                if block_msg is not None:
                    return False, block_msg
            # 4. Coverage, LLM code review, and rubric (each fails fast before running the next)
            if a.coverage == "on" and state["coverage_rounds"] < a.coverage_rounds:
                if state["relevant"] is None:
                    state["relevant"] = _rank_sections(_relevant_sections(load_scope_sections(), a.exclude_note), a.goal)
                unseen = _unseen_sections(state["relevant"], set() if wiki else state["seen_paths"],
                                          "\n".join(state["read_text"]))
                if wiki is not None and a.wiki_related == "on":
                    unseen = _related_first(wiki, load_scope_sections(), state["wiki_reads"], unseen,
                                            "\n".join(state["read_text"]))
                if unseen:
                    shown, text = _coverage_batch(unseen, a.coverage_chars,
                                                  None if pl else (state["plan"] or {}).get("variants") or None,
                                                  label=coverage_label)
                    state["coverage_rounds"] += 1
                    for sec in shown:
                        state["seen_paths"].add(sec["path"])
                    state["read_text"].append(text)
                    log_ev({"tool": "coverage", "round": state["coverage_rounds"], "relevant": len(state["relevant"]),
                            "unseen_before": len(unseen), "shown": [sec["path"] for sec in shown], "chars": len(text)})
                    print(f"  [coverage] round {state['coverage_rounds']}: {len(unseen)}/{len(state['relevant'])} "
                          f"relevant sections unread; showing {len(shown)}", flush=True)
                    left = len(unseen) - len(shown)
                    return False, (
                        f"Not finished: coverage. {len(unseen)} of {len(state['relevant'])} relevant sections in the scope "
                        f"were never read. Here are {len(shown)} of them" + (f" ({left} more after these)" if left else "") +
                        " (most relevant to the goal first). For each, add every in-scope fact the model lacks: a value on the "
                        "right part with its `/// Source: <path> (line N): \"<exact quote>\"` line (copy the path and line "
                        "shown), a new part or requirement if the goal needs it, or a TBD that now has a number. Skip what "
                        "is off-goal or already modelled. If nothing here belongs in the model, just call `finish` again: "
                        f"that is fine. The coverage check ends after {a.coverage_rounds} rounds.\n\n"
                        + text)
            if a.code_review == "on" and not state["review_done"]:
                state["review_done"] = True
                files = "\n\n".join(f"`src/{f}`:\n```rust\n{(src_dir / f).read_text(encoding='utf-8')}```"
                                     for f in files_of if (src_dir / f).exists())
                t0 = time.perf_counter()
                try:
                    review, usage = _one_shot(a, CODE_REVIEW_SYSTEM, CODE_REVIEW_PROMPT.format(goal=a.goal, code=files))
                except Exception as exc:  # a failed review must not end the run
                    review, usage = f"ERROR: {exc}", {}
                log_ev({"tool": "code_review", "seconds": round(time.perf_counter() - t0, 2), "usage": usage,
                        "review": review})
                _transcript(a, {"kind": "code_review", "review": review, "usage": usage})
                print(f"  [review] code review: {'no issues' if review.strip() == 'NO ISSUES' else 'findings'}", flush=True)
                if review.strip() and review.strip() != "NO ISSUES" and not review.startswith("ERROR:"):
                    return False, ("Not finished: a reviewer read the package files for reuse and class hierarchy. "
                                   "Apply the findings you agree with (`edit_file` / `write_files`, keep the check "
                                   "passing and keep every `/// Source:` line with its value); skip one only if it "
                                   "would contradict the sources. Then call `finish` again.\n\n" + review)
            if not state["rubric_done"]:
                state["rubric_done"] = True
                log_ev({"tool": "rubric"})
                print("  [review] rubric self-review requested", flush=True)
                return False, _rubric(pl)
            # 5. Final `cargo test` only once every review/coverage/rubric gate has passed
            ok, test_text = run_checks(run_tests=True)
            if not ok:
                return False, "Not finished: `cargo test` fails.\n" + test_text
            summary = fn_args.get("summary", "")
            log_ev({"event": "finish", "summary": summary, "open_issues": issues})
            print("\n=== MODELING AGENT FINISHED ===\n" + summary, flush=True)
            return True, "ok"

        return False, f"Unknown tool: {name}"

    seed_block = ""
    if a.seed_facts and a.seed_facts.exists():
        seed_block = f"\n\nPre-mined verified facts (`{a.seed_facts.name}`):\n```json\n{a.seed_facts.read_text(encoding='utf-8')[:12000]}\n```"

    shown = "\n\n".join(f"`src/{f}`:\n```rust\n{(src_dir / f).read_text(encoding='utf-8')}```" for f in files_of)
    user_prompt = (
        f"The crate at `{a.crate_dir}` is scaffolded with one file per package (placeholders to replace):\n\n{shown}"
        f"{seed_block}\n\n"
        + ((f"Research with `{'wiki_read` / `wiki_grep' if wiki else 'run_docmem'}`, call `plan_product_line`, ") if pl
           else f"Research with `{'wiki_read` / `wiki_grep' if wiki else 'run_docmem'}`, ")
        + "write the skeleton of all four files with `write_files` (TBD values only) "
        "until the check passes, fill in the values with sources, then call `finish`."
    )

    a._current_files = lambda: "\n\n".join(
        f"`src/{f}`:\n```rust\n{(src_dir / f).read_text(encoding='utf-8')}```" for f in files_of if (src_dir / f).exists())
    try:
        a.transcript_path = a.log_dir / "transcript.jsonl"
        _transcript(a, {"step": 0, "kind": "prompts", "system": system_prompt, "user": user_prompt,
                        "model": a.model, "max_steps": a.max_steps})
        if note := _route_warning(a.provider, a.model):
            print(f"[setup] warning: {note}", flush=True)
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
