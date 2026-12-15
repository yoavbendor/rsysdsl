# Hand-off: a product-line model from a docmem corpus, run by `lifecycle_run`

For whoever runs the modeling lifecycle on a real corpus for the first time (a person, or an agent session that
drives it). The method is [LIFECYCLE.md](../.agents/skills/rsysdsl-modeling/LIFECYCLE.md); this page is the
checklist around it: setup, the wiki, the run, and what to check at each stop.

## 0. What you need

| | |
| --- | --- |
| rsysdsl | this checkout, `cargo build --release -p sysml-cli` (`target/release/rsysdsl`); `lifecycle_run.sh` builds it if missing |
| docmem | a checkout with its venv (`pip install -e .`), and the corpus indexed (`docmem scan … \| docmem index --db KB`) |
| an agent command | one command that takes a prompt on stdin and works in the current folder with shell and file access, e.g. `claude -p --model haiku --dangerously-skip-permissions` (run it in a container or VM you are fine with it changing), or `claude -p --model haiku --allowedTools "Bash Read Write Edit Glob Grep"` |
| disk | about 2 GB per project for the crate's cargo build (`PROJ/target`) |

The project folder `PROJ` goes outside both checkouts. Everything the loop knows is in it.

## 1. The wiki (once per corpus)

The tools read a folder of markdown pages, one per document. Make it from the index:

```bash
docmem scope --db "$KB" save my-product --title "<main document>" ...   # or: docmem export ... --match "<project>"
docmem export --db "$KB" my-product /work/export
docmem vault /work/export /work/vault           # writes /work/vault/my-product/; runs the link check
docmem vault --check /work/vault                # exit 1 on a broken link, heading or front matter
```

`WIKI=/work/vault/my-product`. Before the first round, look at it once:

- **Old and draft copies.** Notes from an `Archive/` or `Drafts/` folder, or with "Status: Superseded" near the top,
  carry `revision_status:` in their front matter and a caution callout. `grep -l '^revision_status:' -r $WIKI` lists
  them. If a current document is listed, its folder name or status line misleads: fix the corpus, not the model.
- **Copies in two formats** (a DOCX and its PDF) carry `same_as:`. The finders list a value once per group.
- **Index built with an older docmem?** The lead section of a page (the text before its first heading) is now
  indexed beside the headed sections. Rebuild into a fresh `--db` to get it.

## 2. Run

```bash
export AGENT_CMD="claude -p --model haiku --dangerously-skip-permissions"
tools/modeling_loop/lifecycle_run.sh /work/model --wiki /work/vault/my-product --review human --max-rounds 10
```

It asks `next.py` what is next and does it, step by step, until the stop rule holds:

- **first model** (Stages 1-2): the agent gets `BRIEF_FIRST.md`; while the crate does not pass its gates (builds,
  tests, lint, every value on its cited line, no scaffold placeholder) it gets the brief again with what still
  blocks it, up to `--max-first-attempts` (4). Then the driver runs `ratchet.py init`: round 0.
- **rounds** (Stage 3): modeler (`BRIEF_ROUND.md`), ratchet, judge prepare, judge (`BRIEF_JUDGE.md`, a fresh call:
  `JUDGE_CMD` if set, e.g. another model), judge apply, reviewer.
- **reviewer**: `--review human` stops the run (exit 4) when disputes need a ruling: rule them with the
  `review.py rule` commands it prints, then run the same command again. `--review agent` gives them to the agent.

The driver keeps no state: rerun the same command after any stop and it continues where the project is.

| exit | meaning | what to do |
| --- | --- | --- |
| 0 | the stop rule holds, or `--max-rounds` reached | section 4 |
| 2 | the first model did not pass its gates | read `PROJ/run/*-first.out.txt` and `python3 tools/modeling_loop/next.py PROJ`; fix or rerun |
| 3 | a step came back without the project moving (agent wrote nothing, a tool failed) | the last `PROJ/run/*.out.txt`; rerun gives it new tries |
| 4 | waiting for a human reviewer | rule, rerun |
| 5 | no agent command | set `AGENT_CMD` |

## 3. What to look at while it runs

- `PROJ/run/log.jsonl`: one line per step (step, round, exit code, seconds); `NNN-<step>-rNN.prompt.md` and
  `.out.txt` beside it.
- **After round 0:** `PROJ/first_notes.md` and `PROJ/crate/PRODUCT_TABLE.md`. Are all the products in the table, and
  every major part of the survey in the model? The rounds fill values and behaviour; they rarely add a product the
  first model missed.
- **Each round:** `rounds/rNN/decision.json`. `rejected` means the round was thrown away and the crate restored (its
  `reasons` say why: a value off its line, a fact gone without a retraction, a build failure). One rejection is
  normal; two in a row on the same reason means the brief or a tool misleads the agent: read the round's
  `notes.md`. `stalled` means kept but nothing new.
- `rounds/rNN/judge.json`: the judge's verdicts. A high `unclear_share` means passages too short to judge.
- `PROJ/disputes.jsonl`: facts the judge found unsupported. They go to the next modeler first.

## 4. The persistent gap list

`PROJ/gap_decisions.jsonl` is the project's one list of finder items that were checked and not modeled. The modeler
writes it with `harvest.py decide` (decisions `duplicate`, `contradicted`, `not_a_value`, `out_of_scope`,
`modeled`), and the tool refuses a reason that the model and the wiki do not support. It is only appended to:

- `gap_report.py --log PROJ/gap_decisions.jsonl` and the stop rule treat a decided item as addressed, so no later
  round reads it again;
- after every kept round the ratchet re-checks each decision against the new model and appends a `reopened`
  record for those that no longer hold (`decision.json`: `reopened_gap_decisions`); they are back in the lists.

To see it: `python3 -c 'import sys,json; [print(json.loads(l)) for l in open(sys.argv[1])]' PROJ/gap_decisions.jsonl`.

## 5. When it is done

`next.py PROJ` says `done: the stop rule holds` and why. Then:

```bash
python3 tools/modeling_loop/truth.py PROJ/rounds/rNN/model.sysml $WIKI      # every value on its cited line
target/release/rsysdsl lint --files PROJ/rounds/rNN/model.sysml --strict --format markdown
python3 tools/modeling_loop/coverage.py PROJ/rounds/rNN/model.sysml --open 40   # the questions left open
```

Open TBDs are gaps the wiki leaves, each with its reason; they are not a reason to continue. New pages in the
wiki, or a new finder, are: rerun the driver. When the wiki is re-exported, lines move: see "When the wiki
changes" in LIFECYCLE.md before the next round.

## 6. Testing the driver

`python3 -m pytest tools/modeling_loop/test_lifecycle_run.py` runs it with a fake agent (a script that plays
modeler, judge and reviewer) offline: the full round sequence to the stop rule, the filled prompts, the judge's own
command, the stops (no progress, max rounds, first-model attempts, human reviewer) and resuming. It does not build
a crate; the first real run is the check of the cargo steps.
