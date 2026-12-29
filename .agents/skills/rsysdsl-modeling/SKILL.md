---
name: rsysdsl-modeling
description: Author, extend, and validate SysML v2 system architectures in strongly typed Rust using rsysdsl (Visio diagrams, system specs with provenance, requirements, guarded state machines, calculations, and ISO 26262 safety contracts). Use when creating or crystallizing a system model in this repository or fixing rsysdsl rustc/Open-MBEE audit errors.
---

# Modeling a system with `rsysdsl`

**Read [`MINI_SKILL.md`](MINI_SKILL.md) first**, whatever model you are: the loop, the rules and the shape of a model on one
page. It lists the topic pages in [`topics/`](topics/); read each when you reach that topic.

- **In one text file, without Rust:** a model can be a `.msysml` file, with the same checks and the same commands
  (`rsysdsl new x.msysml`, `check`, `run`, `view`). Then [`docs/MSYSML.md`](../../../docs/MSYSML.md) is the guide, and none
  of the pages here.
- **From a wiki or a folder of documents:** follow [`LIFECYCLE.md`](LIFECYCLE.md) (first model, improvement rounds, stop
  rule). `python3 tools/modeling_loop/next.py <PROJ> --wiki <WIKI>` prints the stage and the next command.
- **Two or more products from shared parts?** Decide that before you write any Rust:
  [`topics/product-lines.md`](topics/product-lines.md).
- **A large model, phase by phase:** [`references/CHECKLISTS.md`](references/CHECKLISTS.md) (architecture, requirements,
  behaviour, safety).
- **A second pass for what the system does, a third to make it run:** [`lifecycle/BEHAVIOUR.md`](lifecycle/BEHAVIOUR.md),
  [`lifecycle/RUN.md`](lifecycle/RUN.md).

To look something up:

| You need | File |
| --- | --- |
| what an error means | the `fix:` line, [`topics/fixes.md`](topics/fixes.md), [`references/ERRORS.md`](references/ERRORS.md) |
| a short answer on one construct | [`references/REFERENCE.md`](references/REFERENCE.md) |
| a long example (13 patterns; search for `## Pattern`) | [`references/PATTERNS.md`](references/PATTERNS.md) |
| a rule in full, a system word in Rust, reading Visio | [`references/AUTHORING.md`](references/AUTHORING.md) |
| budgets, variants, what-if, slices, traces | [`references/OPERATORS.md`](references/OPERATORS.md) |

With tracing on (`RSYSDSL_TRACE_LOG`), note each new phase in one line:
`rsysdsl note "<intent>" --phase phase-2 --model <name>`.
