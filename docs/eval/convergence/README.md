# Convergence run: does repeated modeling make the model better?

Two models are improved round by round by a Haiku modeler, with K = 8 items per round:

- the Apollo product line (`emit-apollo-line`);
- the OreSat bus (`emit-oresat-bus`).

Each round has five steps:

1. **Modeler**: works from [BRIEF_ROUND.md](BRIEF_ROUND.md), in this order of priority: open disputes, truth flags, the lowest-coverage aspect, then wiki values the model lacks.
2. **Ratchet**: `tools/modeling_loop/ratchet.py round` builds, lints, checks truth, and checks for lost facts. It then accepts the round, calls it stalled, or rejects it and restores the model.
3. **Judge**: `judge.py prepare`, then a separate Haiku judge working from [BRIEF_JUDGE.md](BRIEF_JUDGE.md), then `judge.py apply`. The judge reads the round's new facts and re-checks fixed disputes against the cited passage.
4. **My assessment**: I read the diff and write `assessment.md` (better, same or worse, plus my precision estimate) *before* the held-out score is computed.
5. **Held-out score**: `round_report.py record` scores recall against fact sets that two other Haiku agents wrote from the wiki ([heldout/](heldout/)). The modeler never sees these sets.

Steps 1–3 are what the loop *measures*. Step 5 is what a reader would *get*.

| file | what |
|---|---|
| `results_<project>.jsonl` | one line per round: ratchet decision, loop metrics, judge precision, held-out recall, my verdict |
| `baseline_coverage.md` | question-catalogue coverage of 25 earlier models (behaviour 0% on all of them) |

## Results

<!-- table: python3 round_report.py table /home/user/work/conv/apollo /home/user/work/conv/oresat -->

| project | round | decision | true values | false | facts | coverage | behaviour | judge precision | held-out | value / structure / behaviour | my verdict | my precision |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| apollo | 0 | baseline | 31 | 1 | 81 | 0.438 | 0.0 | 0.75 | 0.052 | 3/31 / 2/33 / 0/32 | baseline | 0.8 |
| apollo | 1 | accepted | 27 | 0 | 81 | 0.438 | 0.0 | – | 0.042 | 2/31 / 2/33 / 0/32 | same | 0.85 |
| oresat | 0 | baseline | 10 | 1 | 86 | 0.491 | 0.0 | 0.615 | 0.157 | 6/19 / 2/20 / 0/12 | baseline | 0.65 |
| oresat | 1 | accepted | 13 | 0 | 86 | 0.491 | 0.0 | 1.0 | 0.157 | 6/19 / 2/20 / 0/12 | same | 0.75 |

## Findings so far

**Round 1: both modelers only repaired.** All the round's items went to disputes and truth flags, as the brief's priorities say.

- The loop measured progress: disputes resolved, truth up to 1.0, and the ratchet accepted the round.
- Held-out recall did not move for OreSat, and it fell for Apollo (value recall 3 → 2).
- The Apollo modeler made the disputed values TBD instead of re-sourcing them:
  - the Saturn V height of 363 ft, which the judge called the height of the stack with the spacecraft on top;
  - four "flights = 1" counts.
- The ratchet has no way to see that a TBD carries less than a value.
- My verdicts ("same") were closer to the held-out result than the loop's "accepted, 5 resolved".
- **Lesson:** "disputes resolved" rewards deleting a value as much as fixing it.

**Tool defects the round exposed, now fixed:**

- `judge.py prepare` took a fact's source from its first ledger record. A re-sourced fact was therefore judged against its old line. The first OreSat re-check returned 2 false "not_stated" verdicts; the re-run with the current sources returned 3/3 supported.
- **The product slice kept a state machine whose subject module the product lacks.** Every product without that module then failed its audit. This is why the Apollo modeler built a Lunar Module state machine and reverted it. Behaviour on a module only some products have could not be modeled at all. The fix is in `crates/sysml-emit/src/product_line.rs`; the test is `crates/sysml-dsl/tests/product_line_state_on_module.rs`.
