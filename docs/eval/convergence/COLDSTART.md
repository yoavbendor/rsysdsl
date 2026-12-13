# Cold-start test: does a fresh agent follow the lifecycle on its own?

**Setup.** A fresh Haiku 5.5 agent was given only:
- a wiki path, the rsysdsl checkout and a project folder;
- "start from its agent instructions and its modeling skill";
- a limit: stop when the process says the model is done, or after two improvement rounds.

It was not told about `LIFECYCLE.md` or `next.py`. Its tools were Read, Write, Edit, Grep, Glob and Bash. It had no second agent to act as judge.

The wiki was new to the loop: six English Wikipedia pages on the Boeing 737 family and its CFM56 and LEAP engines (3,447 lines, 28 tables). They were built with `docmem scan-mediawiki`, `index`, `export` and `vault`.

## What it did

**Found the process unprompted.** It went from `AGENTS.md` to `SKILL.md`, `LIFECYCLE.md` and `lifecycle/BRIEF_FIRST.md`. At step 1 it ran `next.py`, then followed `next.py`'s output from stage to stage. Its log names the file or command output behind each step.

**Stage 1.** It found 13 products (737-100 to -900ER, MAX 7 to 10) and chose a product line. It scaffolded with `rsysdsl new --product-line --dir PROJ/crate`.

**Stage 2.** It wrote the four layers and fixed:
- compile errors (unit expressions);
- lint (`duplicate_part_shape`: an abstract engine base);
- truth (49 of 126 quotes were whole table rows: replaced by the product's own cell).

`ratchet init` accepted it as round 0, with 126 true values and 171 facts.

**Stage 3, two rounds.**

| Round | What happened | True values | Facts |
|---|---|---|---|
| 1 | First try rejected: 2 facts lost when the engines moved under a new base. The modeler retracted them with a reason and the second try was accepted. Added engine thrust and weight ranges, the fan, speed trim, MCAS and glass cockpits. | 140 | 230 |
| 2 | 3 items (winglets, 2 TBDs). The rest of the plan was declined with reasons. | 140 | 242 |

Every value was on its cited line in every round (truth 140/140), and lint was clean. It judged in a separate pass that read only the batch, and said so. It stopped at the two-round limit; `next.py` still asked for round 3 (the stop rule did not hold).

## What it found wrong, and what was fixed

| Finding | Cause | Fix |
|---|---|---|
| 19 of 20 round-0 verdicts were `unclear`, yet precision read 1.0 | A fact cited a table row, but the judge's excerpt (±2 lines) cut off the header row that says whose column it is. Precision leaves `unclear` out. | `judge.passage` adds the table's header row to the excerpt. `judge.json` reports `unclear_share`. |
| A rejected round left the next build on the rejected code | `restore` extracted the old source with its old mtimes, so cargo kept the rejected binary. The accepted round 1 was emitted from stale code, and its `src.tar` held round-0 source. | `restore` touches the restored files. Test: `test_restore_makes_cargo_rebuild`. |
| It wrote the Rust model before `PRODUCT_TABLE.md` | Its own choice; SKILL Phase 0 says table first | none (it reported the deviation) |
| Unit expressions (`a * FT * FT * FT`) and user constants are refused in `attr(default = ...)` | grammar: a literal, or a literal times a prelude constant | open: ERRORS.md could say so |
| A feature with only `perform` still raised PL002 | the skill says it is enough | open: check the skill text against the lint |
| `K=8` items with 3 real candidates left in round 2 | the brief asks for K; declines are allowed with reasons | none: it declined with reasons, as the brief says |

**Reading.**
- **Understood:** a fresh agent found and followed start → first model → rounds from the repo's own instructions.
- **Gaps it exposed:** two tool defects, now fixed, and two skill texts that are open.
- **Round 2 added little:** no new true values. The finders had less to offer on this wiki once its tables were read. That is the case the stop rule is meant to end after a second such round.
