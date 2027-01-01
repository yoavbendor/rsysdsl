# `rsysdsl`: start here

You write a **system model in Rust** (`struct`, `enum`, `#[sysml::*]`), or as text in a `.msysml` file. The compiler checks ports, connections, units and
requirement ids; `rsysdsl` checks the rest and writes valid SysML v2 for any SysML viewer.

**Keep your context small:** read the one page for your job, then a topic page when you reach that topic.

| Your job | Read |
| --- | --- |
| model a system in one text file, without Rust | [`docs/MSYSML.md`](docs/MSYSML.md): the whole language and method on one page; `rsysdsl new m.msysml`, then `check` and `run` |
| model a system in Rust | [`MINI_SKILL.md`](.agents/skills/rsysdsl-modeling/MINI_SKILL.md): the whole method on one page, with a list of topic pages (power, mechanics, communication, requirements, behaviour, simulation, software, safety, product lines) |
| model from a wiki or a folder of documents | [`LIFECYCLE.md`](.agents/skills/rsysdsl-modeling/LIFECYCLE.md); `python3 tools/modeling_loop/next.py <PROJ> --wiki <WIKI>` says the next step |
| a network of cameras, switches and ECUs | [`rsysdsl-network`](.agents/skills/rsysdsl-network/SKILL.md): do not model packets or queues yourself |
| a simulation program or its live page | [`rsysdsl-simulation`](.agents/skills/rsysdsl-simulation/SKILL.md) |
| review a model somebody wrote | [`EVAL_SKILL.md`](.agents/skills/rsysdsl-modeling/EVAL_SKILL.md) |
| let a small or local model write one | [`tools/modeling_loop/`](tools/modeling_loop/); before you change that loop: [`HARNESS.md`](tools/modeling_loop/HARNESS.md) |

## Rules for every job

1. **Models live outside this repository:** `rsysdsl new <name>` makes `~/my_sys/<name>`. `examples/` is for the examples of
   the library only.
2. **Edit Rust, never a `.sysml` file.** That file is written for you.
3. **Never invent** a requirement, a number, a limit or a unit. A gap is a TBD with its reason (`tbd_value = "reason"`).
4. **Never make a check pass by changing what it checks:** no changed limit, no copied value, no removed test.
5. **Keep the line `sysml_checks!(build_model);`** (a network: `sysml_net::sysml_checks!(network);`). Without it the model is
   unchecked: runs warn, pages carry a watermark.
6. **After every edit** run `rsysdsl check` and repair what its `fix:` lines say; at the end `cargo test`. A pass is not
   yet proof: read the `Readiness:` line. A requirement without `bind(..)` or a test case is not met.

## Install and first run

```bash
cargo install --path crates/sysml-cli   # once, from this folder, and after each update
rsysdsl new my_system                   # --split: one file per package; --product-line; --network
cd ~/my_sys/my_system && rsysdsl check
rsysdsl view target/my_system.sysml --view interconnection -o target/my_system.html   # a page to look at
```

Without installing: `cargo run -q -p sysml-cli -- <command>`.

## To look something up

- What a code of a finding means: `rsysdsl explain <code>` ([`docs/CODES.md`](docs/CODES.md) has them all)
- An error that its `fix:` line does not solve: [`fixes.md`](.agents/skills/rsysdsl-modeling/topics/fixes.md), then
  [`ERRORS.md`](.agents/skills/rsysdsl-modeling/references/ERRORS.md)
- How to write one thing, in short: [`REFERENCE.md`](.agents/skills/rsysdsl-modeling/references/REFERENCE.md); long examples:
  [`PATTERNS.md`](.agents/skills/rsysdsl-modeling/references/PATTERNS.md)
- All rules in full, a table from system words to Rust, reading Visio files, the phases of a large model:
  [`AUTHORING.md`](.agents/skills/rsysdsl-modeling/references/AUTHORING.md),
  [`CHECKLISTS.md`](.agents/skills/rsysdsl-modeling/references/CHECKLISTS.md)
- Commands for design questions (budgets, variants, what-if, slices, traces):
  [`OPERATORS.md`](.agents/skills/rsysdsl-modeling/references/OPERATORS.md); all commands: [`docs/COMMANDS.md`](docs/COMMANDS.md)
- The ready parts: [`crates/sysml-std/`](crates/sysml-std/). Examples: [`examples/starter_model/`](examples/starter_model/) is
  the smallest; [`examples/dishwasher/`](examples/dishwasher/), [`examples/power_tools_line/`](examples/power_tools_line/) (a
  product line), [`examples/automotive_aeb/`](examples/automotive_aeb/) (software and safety). Never copy their values.
- How the library works: [`docs/HOW_IT_WORKS.md`](docs/HOW_IT_WORKS.md). Earlier plans: [`docs/ARCHIVE.md`](docs/ARCHIVE.md).
