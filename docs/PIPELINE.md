# From documents to a SysML model: the pipeline on one page

> The default process, from a markdown wiki to the best model it supports (first model, then improvement rounds
> until a stop rule holds), is [`.agents/skills/rsysdsl-modeling/LIFECYCLE.md`](../.agents/skills/rsysdsl-modeling/LIFECYCLE.md);
> `tools/modeling_loop/next.py` prints the next step. The docmem agent loop below is one way to write the first
> model; its output enters the lifecycle at Stage 2.

docmem turns source documents into a verified knowledge base (KB). rsysdsl's modeling loop
(`tools/modeling_loop/modeling_agent_loop.py`) lets a model (Claude Haiku, Gemma, any OpenAI-compatible model) read
that KB and write an `rsysdsl` model: Rust structs with `#[sysml::...]` attributes that `rustc` checks
and that compile to SysML v2. Every value in the model quotes the passage it came from.

```mermaid
flowchart LR
  subgraph docmem
    D[Documents<br/>md, html, rst, pdf, csv, wiki, Confluence] -->|scan + readers| S[sections and passages]
    S -->|index| KB[(KB)]
    KB -->|scope save| SC[scope: the documents for one product]
  end
  subgraph loop["modeling loop (rsysdsl tools/modeling_loop/)"]
    SC -->|find / read / next-fact| R[research]
    R --> P[plan_variants:<br/>what is shared, what is per variant]
    P --> K[skeleton: architecture,<br/>TBD values]
    K -->|check passes| F[fill: values with<br/>Source quotes]
    F --> C[coverage: unread sections]
    C --> V[code review:<br/>reuse and hierarchy]
    V --> U[rubric] --> FIN[finish]
  end
  subgraph rsysdsl
    K & F -.->|every write| CHK[rsysdsl check:<br/>rustc + strict audit + lint]
    FIN --> E[.sysml, lint, tbd, view]
  end
```

## Steps

| Step | Where | What it guarantees |
| --- | --- | --- |
| Scan | `docmem scan` (docmem: `docmem/scan.py`, `docmem/readers.py`) | Each passage keeps its byte range and hash in the file, or in the reader's rendering of it, so it can be read back and checked. |
| Index and scope | `docmem index`, `docmem scope save` | Retrieval and fact mining stay inside the named product's documents. |
| Research | loop tool `run_docmem` | The model only cites passages it has read with status `ok`. |
| Plan variants | loop tool `plan_variants` | Components every variant has (or that the sources call the shared platform) go on the abstract base, once. |
| Skeleton | loop tools `write_files` / `edit_file`, phase `skeleton` | The architecture compiles before any number is written; values are refused in this phase. |
| Fill | same tools, phase `fill` | Every value has a `/// Source: <path> (line N): "quote"`; the loop lists quotes that are not in what was read. |
| Coverage | `finish`, up to 6 rounds | The model sees every relevant section it never read, labelled with the variant the structure ties it to. |
| Code review | `finish`, one tool-free model call | A reviewer reads the package files for reuse and class hierarchy; the model applies the findings. |
| Rubric | `finish` | A last self-check: instances specialize classes, limits are requirements, values sit on the right element. |
| Check | `rsysdsl check` after every write | rustc (ports, specializations, units), strict OMG audit, and lint warnings (repeated parts and attributes, renamed copies, counts as attributes) all gate the loop. |

## Words used throughout

- **KB**: a docmem knowledge base folder (`--db`).
- **Scope**: a saved list of KB documents for one product (`docmem scope save`).
- **Reader**: a function that renders a file format to markdown for scanning (`docmem scan --list-readers`).
- **Skeleton / fill**: the two phases of loop v3: structure with TBD values first, then sourced values.
- **TBD**: a value the sources do not give, written as `tbd_value = "reason"`; `rsysdsl tbd` lists them.
- **Variant**: one product of a product line (a model, a build, a mission); it specializes the abstract base.

## Who owns what

- **rsysdsl** owns modeling: the DSL, `rsysdsl check` / lint / audit, the modeling skill, and the agent loop in
  `tools/modeling_loop/` (`modeling_agent_loop.py`, `model_from_docs.py`, their tests).
- **docmem** is the knowledge-base library the loop calls: `scan`, `index`, `scope`, `find`, `read`, `next-fact`,
  its agent guide `MINI_SKILL.md` (put in the loop's prompt), and its Python package (LLM client, `variant_tag`).
  The loop runs on a Python that has docmem installed, usually docmem's own `.venv`.

## Run it

From the rsysdsl repository root, with `DM` = the docmem checkout (its `.venv` set up per its `WORK.md`):

- One command, documents to a checked model:
  `$DM/.venv/bin/python tools/modeling_loop/model_from_docs.py --docs <folder> --product "the P-series pumps" --work <dir> --model <id>`
  (or `--kb <kb> --scope <scope>` instead of `--docs` to reuse a KB).
- The loop alone: `$DM/.venv/bin/python tools/modeling_loop/modeling_agent_loop.py --help` (`--variant-plan`,
  `--code-review`, `--coverage`, `--cargo-cache`, `--variation`), or `tools/modeling_loop/modeling_agent_loop.sh`.
- Tests: `python3 -m pytest tools/modeling_loop` (no LLM, no cargo).
- Evaluations and their results: docmem `docs/eval/<date>-<topic>/` (each has a README or RESULTS file).
- The rsysdsl authoring side: `AGENTS.md` and `.agents/skills/rsysdsl-modeling/`.
