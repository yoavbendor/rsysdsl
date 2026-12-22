# Modeling agent loop: documents -> checked rsysdsl model

A model (Claude Haiku, or any OpenAI-compatible model) researches a docmem knowledge base and writes an
rsysdsl model crate; every write is checked with `rsysdsl check` (rustc + strict OMG audit + lint).
Phases, tools and guarantees: [`docs/PIPELINE.md`](../../docs/PIPELINE.md).

**From a markdown wiki to the best model it supports, the default process:**
[`LIFECYCLE.md`](../../.agents/skills/rsysdsl-modeling/LIFECYCLE.md). `next.py PROJ --wiki WIKI` prints the stage and
the next command; the round tools are `ratchet.py`, `judge.py`, `review.py`, `ledger.py`, `truth.py`, `coverage.py`, `rebase.py` (after a re-export)
and the finders `gap_report.py`, `part_finder.py`, `behaviour_finder.py`, `req_finder.py`; `round_lists.py PROJ N` runs them all for a round into `rounds/rNN/lists.md`. The agent loop below is another way to a
first model.

| File | What |
|---|---|
| `modeling_agent_loop.py` | The loop: skeleton -> fill (loop v3), `plan_variants`, coverage rounds, structural review, LLM code review, rubric, prompt cache, `--cargo-cache`, `--variation` |
| `modeling_agent_loop.sh` | Wrapper that picks docmem's venv Python |
| `lifecycle_run.py`, `lifecycle_run.sh` | Runs the whole LIFECYCLE.md loop unattended: `next.py` says the step, the driver runs the tools and hands agent steps to `$AGENT_CMD` (prompt on stdin); see `docs/HANDOFF_LIFECYCLE.md` |
| `harvest.py` | `decide`: record a finder item checked and not modeled in `PROJ/gap_decisions.jsonl` (the reason is checked; the ratchet reopens decisions a later model no longer supports) |
| `model_from_docs.py` | One command: build the KB with docmem (`scan`, `index`, `scope save`), run the loop, write check/lint/tbd reports |
| `test_modeling_agent_loop.py` | Unit tests (no LLM, no cargo): `python3 -m pytest tools/modeling_loop` |
| `test_replay_round.py`, `fixtures/replay/` | The lifecycle end to end with the real tools (next.py, ratchet with cargo and `rsysdsl lint`, judge, review) over a fixture wiki and crate; only the agent is replayed (`fixtures/replay/agent.py`, four recorded rounds: accepted, rejected, reviewer, dispute fixed). Needs cargo and an rsysdsl binary, else skips; CI requires them (`RSYSDSL_REPLAY_REQUIRED=1`) |

docmem is the knowledge-base library the loop calls. Run the loop with a Python that has docmem installed
(docmem's `.venv`); the loop finds docmem's `MINI_SKILL.md` through the installed package, `$DOCMEM_REPO`, or a
sibling `docmem` checkout, and the `docmem` CLI next to that Python (or `$DOCMEM_BIN`).

```bash
# from the rsysdsl repo root; DM = the docmem checkout
cargo build --release -p sysml-cli            # the loop uses target/release/rsysdsl when present
$DM/.venv/bin/python tools/modeling_loop/modeling_agent_loop.py --provider anthropic --api-base https://api.anthropic.com \
  --model claude-haiku-5-5 --max-steps 40 --kb <kb> --scope <scope> \
  --crate-dir ~/my_sys/pumps --crate-name pumps --log-dir /tmp/pumps_logs --product "the P-series pumps"

# or from a folder of documents
$DM/.venv/bin/python tools/modeling_loop/model_from_docs.py --docs ~/specs/pumps --product "the P-series pumps" \
  --work ~/work/pumps --model claude-haiku-5-5
```

**Bringing in a harness of your own** (for example for a local OpenAI-compatible server): read [`HARNESS.md`](HARNESS.md).

Running Claude: use `--provider anthropic`. An OpenAI-compatible bridge usually does not hand the model's reasoning back from step to
step. The loop sends the whole conversation unchanged each step; a compaction (`--context-budget`, or a full context window)
costs the model its reasoning so far, so leave the budget off unless a run needs it. `--effort high` makes the model think
more. `--max-usd` uses the model's own prices; give `--prices` for a model the loop does not know.

Keep examples in these files on invented products: `crates/sysml-cli/tests/no_eval_domain_terms.rs` fails on
eval-corpus names in this folder (test files excepted).

`fixtures/corporate_wiki/` is docmem's vault of its corporate-shaped corpus (docmem `tools/corporate_corpus.py`:
revisions, variant folders, a PDF and HTML copy, a value two documents state differently, ICD workbooks). The
`test_corporate_*` tests run the finders and the unit check on it; the shapes not handled yet are strict xfails.
