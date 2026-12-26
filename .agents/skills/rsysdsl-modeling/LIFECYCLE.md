# From a markdown wiki to the best model it supports: the lifecycle

This is the default way to build an rsysdsl model from a set of documents: a folder of markdown pages, one page
per source document, `[[Page#Heading]]` links between them (a MediaWiki export, a docs folder, a docmem wiki
export). It has four stages. **At any moment, one command says where a project is and what to run next:**

```bash
python3 <RSYSDSL>/tools/modeling_loop/next.py <PROJ> --wiki <WIKI>     # --wiki until round 0 records it
```

`<PROJ>` is a project folder you choose, outside the rsysdsl checkout. It holds the crate (`<PROJ>/crate`) and the
loop's records (`config.json`, `ledger.jsonl`, `disputes.jsonl`, `gap_decisions.jsonl`, `rounds/rNN/`). Run `next.py` after every step and
do what it prints; this page says why.

```
 1 START            2 FIRST MODEL                 3 IMPROVE (one round, repeated)                 4 DONE
 one product or  -> skeleton -> fill -> check -> modeler -> ratchet -> judge -> reviewer -> ... -> stop rule
 a product line?    exit: gates clean, round 0     each round kept only if it is no less true        holds
```

Other entry points (the docmem agent loop `modeling_agent_loop.py`, `model_from_docs.py`, the small-model JSON
pipeline) still work; they produce a first model. Any crate, however written, enters this lifecycle at Stage 2.

## Who does what

| Role | Who | Reads | Writes |
| --- | --- | --- | --- |
| modeler | you, or an agent you give the brief | the wiki, the crate, the skill | the crate, `rounds/rNN/plan.md`, `notes.md` |
| ratchet | `ratchet.py` (no model) | the crate, the wiki, the ledger | `rounds/rNN/decision.json`, restores a rejected round |
| judge | a **second reader**, never the modeler | only `judge_batch.md` | `judge_verdicts.jsonl` |
| reviewer | you (the orchestrator) | disputes the loop keeps meeting, their passages | a ruling per dispute |

The judge must not be the agent that wrote the facts: give [lifecycle/BRIEF_JUDGE.md](lifecycle/BRIEF_JUDGE.md) to
a fresh agent (a subagent is fine) with nothing else. If you have no second agent, judge in a fresh pass that reads
only the batch file, and say so in the round's notes: a self-judged round is weaker evidence.

## Stage 1: start

1. Read the wiki's index or main pages (the ones most pages link to). List what the wiki describes.
2. **One product or a product line?** Two or more products (versions, editions, missions, configurations) built
   from shared parts make a product line: SKILL.md Phase 0 and PATTERNS Pattern 11. Write the product x component
   table first (`PRODUCT_TABLE.md` in the crate, each cell with its source page and line).
3. Scaffold the crate inside the project folder:
   `rsysdsl new <name> --product-line --dir <PROJ>/crate` (product line) or `rsysdsl new <name> --dir <PROJ>/crate`.

Exit: `<PROJ>/crate` builds (`next.py` moves to Stage 2).

## Stage 2: the first model

Build the whole model once, from the pages, in the order of SKILL.md's phases: skeleton (every product, module,
part and link the wiki names, values as TBDs with reasons), then values, then behaviour and requirements. The
brief for an agent doing this is [lifecycle/BRIEF_FIRST.md](lifecycle/BRIEF_FIRST.md).

Every value carries its source, the same way in every stage:

```rust
/// Source: <Page>.md (line 42): "a dry mass of 120 kg"
#[sysml::attr(default = 120.0, unit = "kg")]
pub dry_mass: Quantity<f64>,
```

The quote is copied from that line and contains the value as written (`truth.py` checks both). New parts, ports,
actions, state machines and requirements get a doc with a `Source:` line too.

Exit (`next.py` checks the first four; you check the last two):

- the crate builds and emits, `rsysdsl lint --strict` is clean;
- every value is on its cited line (`truth.py <model.sysml> <WIKI>` lists none);
- no scaffold placeholder is left, and the model states at least one sourced value;
- product line: `rsysdsl product-matrix` reproduces `PRODUCT_TABLE.md`, and every product slice audits;
- every product and every major part the wiki's main pages name is in the model, or in a note saying why not.

Then `ratchet.py init <PROJ> --bin <emit-binary> --wiki <WIKI>` (the command `next.py` prints) makes this model
round 0. It refuses a model that fails the gates.

## Stage 3: improve, one round at a time

`next.py` prints the steps of each round in order:

1. **Modeler**: [lifecycle/BRIEF_ROUND.md](lifecycle/BRIEF_ROUND.md) with `<K>=8` items: open disputes first, then
   false values, then the aspect with the least coverage, then what the finders list. Two items are always values
   (`gap_report.py --values`). The finders: `gap_report.py` (values and names the wiki states and the model lacks),
   `part_finder.py` (parts a passage says an element has), `behaviour_finder.py` (passages about order, states,
   triggers, flows), `coverage.py --open` (the questions the model leaves open); `rsysdsl lint` adds `skipped_steps`
   (an event after which the run ends as if steps had been done that were not). A finder item the modeler
   checks and does not model (already there, contradicted, not a value, out of scope) goes into
   `<PROJ>/gap_decisions.jsonl` with `harvest.py decide`, which checks the reason; `gap_report.py --log` and the
   stop rule then count it as addressed, so no later round reads it again. The file is the project's one list of
   decided gaps: it lives across rounds and is never rewritten, only appended to.
   **The first round is about what the system does**: [lifecycle/BEHAVIOUR.md](lifecycle/BEHAVIOUR.md) goes into the
   brief where `<FOCUS>` stands, until one round is kept. It is worth its cost for a strong modeler too: on one
   article about a dishwasher, scored blind against 36 facts, it took two small-model runs from 10 to 13 and 14 facts
   and two runs of a larger model from 18 and 17 to 21 and 22.
   **When the model is to be simulated, the second round makes it run**: [lifecycle/RUN.md](lifecycle/RUN.md) stands there
   then (`ratchet.py init --simulate` or `lifecycle_run.py --simulate`; in a running project `"simulate": true` in
   `<PROJ>/config.json`). It is about behaviour, not about finding more facts. On the dishwasher article, in four of four
   runs (two small-model, two larger-model) the whole cycle and its faults ran afterwards with each state switching its
   parts, where before only the name of the state changed, and no number was invented. The runs showed a rinse without
   water, a choice read too late and a repeat count nothing used. It takes two to three times as long as another round.
2. **Ratchet**: `ratchet.py round <PROJ> N`. It keeps the round only if it builds, lint is clean, every value
   added or changed is on its cited line, and no fact is gone without `ledger.py retract` and a reason; otherwise
   it restores the crate and the round is lost. A kept round with nothing new is `stalled`. After a kept round it
   re-checks every decision in `gap_decisions.jsonl` against the new model and reopens those it no longer
   supports (`decision.json`'s `reopened_gap_decisions`): they are back in the finders' lists.
3. **Judge**: `judge.py prepare <PROJ> N`, the judge agent on the batch, `judge.py apply <PROJ> N`. Facts the
   judge finds unsupported become open disputes; the next modeler must fix or retract them. A batch holds the
   round's new facts first, then facts no earlier batch judged (values first), so the first model's facts are all
   read by a judge over the rounds. `judge.json`'s `unclear_share` says when passages were too short to judge.
4. **Reviewer**: when `next.py` says disputes need a ruling (one fixed and disputed again, or open two rounds),
   read the passage and rule: `review.py rule <PROJ> --id <ID> --ruling uphold|overrule --note "<why>" --round N`. Uphold when
   the judge is right (the modeler must fix it), overrule when the passage does state the fact.

Measure progress by what the ratchet reports (true values, structure and behaviour facts, disputes resolved),
not by coverage: coverage is a ratio and falls when you add elements, as a fuller model should.

## Stage 4: done, the stop rule

`next.py` stops the loop when, over the last two rounds, either

- the modeler wrote `Lists used up: yes` both times (every finder list had nothing left the wiki states), or
- neither round added a true value or a structure or behaviour fact, and no dispute is open.

A rejected round counts as adding nothing. Coverage below 100% is not a reason to continue, and open TBDs are
not either: a TBD is a gap the wiki leaves, with its reason. New wiki pages, or a new finder, are reasons to run
another round.

## Running the lifecycle unattended

`lifecycle_run.py <PROJ> --wiki <WIKI>` (or `lifecycle_run.sh`) runs the whole loop: it asks `next.py` what is
next, runs the deterministic steps itself (ratchet, judge prepare and apply) and hands each agent step (first
model, modeler, judge, and the reviewer unless `--review human`) to the command in `AGENT_CMD`, the prompt on
stdin. It keeps no state of its own, so it resumes where `next.py` says the project is; prompts, outputs and
timings go to `<PROJ>/run/`. The run checklist: `docs/HANDOFF_LIFECYCLE.md` in the rsysdsl checkout.

## When the wiki is not markdown

Convert it first: docmem's `wiki export` writes one markdown page per document with the `Related` links. The
tools need only `.md` files.

## When the wiki changes

A Source line is a page and a line number, so a re-export (an updated document, a new page, moved `Related:`
lines) shifts lines. Before the next round:

```bash
python3 <RSYSDSL>/tools/modeling_loop/rebase.py <PROJ>/crate <WIKI> --write --proj <PROJ> --round <last round>
```

It moves the line number of every quote still on its page, and opens a `source_changed` dispute for each value
whose quote is gone, so the next round re-checks only what changed.
