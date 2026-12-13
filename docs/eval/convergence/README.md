# Convergence run: does repeated modeling make the model better?

Two models were improved by a Haiku modeler over five rounds each, with K = 8 items per round:

- the Apollo product line (`emit-apollo-line`);
- the OreSat bus (`emit-oresat-bus`).

The question was whether the loop's own measures of improvement agree with an outside measure, and with mine.

## The round

Each round has five steps:

1. **Modeler**: a Haiku modeler works from [BRIEF_ROUND.md](../../../.agents/skills/rsysdsl-modeling/lifecycle/BRIEF_ROUND.md), in this order of priority:
   - open disputes;
   - values whose quote is not on the cited line;
   - the lowest-coverage aspect;
   - wiki values and parts the model lacks.
2. **Ratchet**: `tools/modeling_loop/ratchet.py round` builds, lints, checks every value against its cited line, and checks that no fact was lost without a recorded reason. It then accepts the round, calls it stalled, or rejects it and restores the model.
3. **Judge**: `judge.py prepare`, then a separate Haiku judge working from [BRIEF_JUDGE.md](../../../.agents/skills/rsysdsl-modeling/lifecycle/BRIEF_JUDGE.md), then `judge.py apply`. The judge reads the round's new facts against the cited passage and re-checks fixed disputes. Version and option relations are left out of judging; they are design choices.
3b. **Reviewer** (from round 6): `tools/modeling_loop/review.py list PROJ` lists the disputes the loop keeps meeting: disputed again after a fix, or open for 2 rounds. The reviewer rules on each with `review.py rule`: `overrule` (the fact stands) or `uphold` (the modeler must fix or retract it).
4. **My assessment**: I read the diff and the cited passages, and write `assessment.md` (better / same / worse, and my precision estimate) *before* the held-out score is computed.
5. **Held-out score**: `round_report.py record` scores recall against fact sets that two other Haiku agents wrote from the wiki ([heldout/](heldout/)). The modeler never sees these sets: 105 Apollo facts and 60 OreSat facts, covering values, structure and behaviour.

Steps 2 and 3 are what the loop *measures*. Step 5 is what a reader *gets*.

## Files

| file | what |
|---|---|
| `results_<project>.jsonl` | one line per round: ratchet decision, loop metrics, judge precision, held-out recall (and `heldout_v1`, the score before the scorer fix below), my verdict |
| `baseline_coverage.md` | question-catalogue coverage of 25 earlier models (behaviour 0% on all of them) |
| `heldout_score.py`, `round_report.py` | the held-out scorer and the round recorder (`table PROJ...` prints the table below) |

## Results

| project | round | ratchet | true values | facts | coverage | behaviour cov. | judge precision | held-out | value / structure / behaviour | my verdict | my precision |
|---|---|---|---|---|---|---|---|---|---|---|---|
| apollo | 0 | baseline | 31 | 81 | 0.44 | 0.00 | 0.75 | 0.052 | 3/31 / 2/33 / 0/32 | – | 0.80 |
| apollo | 1 | accepted | 27 | 81 | 0.44 | 0.00 | – | 0.042 | 2/31 / 2/33 / 0/32 | same | 0.85 |
| apollo | 2 | accepted | 29 | 105 | 0.41 | 0.16 | 1.00 | 0.052 | 2/31 / 2/33 / 1/32 | better | 0.90 |
| apollo | 3 | accepted | 29 | 123 | 0.53 | 0.16 | 0.33 | 0.062 | 2/31 / 2/33 / 2/32 | better | 0.85 |
| apollo | 4 | accepted | 29 | 120 | 0.55 | 0.16 | 0.00 | 0.062 | 2/31 / 2/33 / 2/32 | same | 0.70 |
| apollo | 5 | accepted | 29 | 132 | 0.53 | 0.32 | 0.88 | 0.073 | 2/31 / 2/33 / 3/32 | better | 0.85 |
| apollo | 6 | accepted | 34 | 141 | 0.53 | 0.34 | 0.82 | 0.083 | 3/31 / 2/33 / 3/32 | better | 0.85 |
| oresat | 0 | baseline | 10 | 86 | 0.49 | 0.00 | 0.62 | 0.196 | 8/19 / 2/20 / 0/12 | – | 0.65 |
| oresat | 1 | accepted | 13 | 86 | 0.49 | 0.00 | 1.00 | 0.196 | 8/19 / 2/20 / 0/12 | same | 0.75 |
| oresat | 2 | accepted | 13 | 94 | 0.51 | 0.14 | 0.00 | 0.196 | 8/19 / 2/20 / 0/12 | better | 0.75 |
| oresat | 3 | accepted | 13 | 96 | 0.53 | 0.23 | 0.67 | 0.216 | 8/19 / 2/20 / 1/12 | better | 0.80 |
| oresat | 4 | accepted | 13 | 96 | 0.52 | 0.21 | 1.00 | 0.216 | 8/19 / 2/20 / 1/12 | same | 0.80 |
| oresat | 5 | accepted | 15 | 107 | 0.51 | 0.26 | 0.91 | **0.314** | 12/19 / 3/20 / 1/12 | better | 0.90 |
| oresat | 6 | accepted | 17 | 123 | 0.49 | 0.27 | 1.00 | **0.353** | 12/19 / 4/20 / 2/12 | better | 0.85 |

Over five rounds held-out recall rose for both models: Apollo from 5.2% to 7.3%, OreSat from 19.6% to 31.4%. Truth was 100% from round 1 on, and no round was rejected. Round 6 (below) took them to 8.3% and 35.3%.

Round 6 rows were scored after a second scorer fix: a subject alias also matches without its generic words, so "the descent propulsion system has a thrust of ..." is credited to `LunarModule.descentPropulsionThrust`. This changed no earlier round.

## Findings

### 1. Loop-measured improvement vs held-out improvement

Score each round by whether held-out recall rose:

| measure | agrees with held-out | why it fails |
|---|---|---|
| ratchet decision | no information: "accepted" all 10 rounds | it guards against loss and falsehood; it does not measure gain |
| "disputes resolved" | no | Apollo r1 resolved 5 by deleting values (recall fell); Apollo r4 resolved 8 by moving links (recall flat) |
| coverage | no, often backwards | it is a ratio; each new element adds questions. Apollo r2 and r5, two of the best rounds, *lowered* coverage. Apollo r4, a pure repair round, raised it |
| facts count | roughly | it rose in all 5 rounds where recall rose, but also in OreSat r2, which held-out did not reward |
| judge precision | no | it swings from 0.0 to 1.0 on batches of 1 to 20 facts, and is often stricter than the source warrants |
| **my verdict** | **best** | "better" in all 5 rounds where recall rose. "same" in 4 of the 5 flat or falling rounds; the exception is OreSat r2, which I called better but thin |

The loop's own measures could not tell repair from growth, and sometimes not repair from loss.

A reader with the passages could. That held even though my verdicts were written before the held-out score and the scorer is mechanical.

### 2. Monotone? Only once the tools pointed at content

Recall never fell after Apollo r1, the round that deleted values. It rose in steps. Each step followed a change to what the modeler was shown or asked, not more rounds of the same:

- **OreSat r5** (19.6% → 31.4%), after `part_finder.py` and a brief that asks for all K items. In OreSat r4 the modeler had stopped after 1 of 8 items, reporting that "the wiki states nothing more". The wiki still named a dozen components the model lacked: 16 GB storage, 3 magnetorquers, battery packs, magnetometers, the star camera.
- **Apollo r2**, after a fix to product slicing. A state machine on a module that only some products have had broken every other product's audit, so behaviour could not be modeled at all. Behaviour coverage went from 0 to 16%.
- **Apollo r5**, after "disputes with one cause are one item". The modeler added the docking-mechanism part that three judges had asked for, in one item, and used the rest on behaviour.

Without those changes, the rounds converged on polishing: re-sourcing, moving facts, deleting disputed values. That is the honest answer to "does repetition converge?" Repetition converges on what the tools point at. When they point at nothing new, it stalls, and it still looks like progress by its own measures.

### 3. What still limits Apollo

Held-out recall for Apollo is 7%. The missing facts are mostly engine, stage and launch-escape figures: thrust, burn times, masses.

- The priority order sends the modeler to the lowest-coverage aspect (behaviour, interfaces, requirements) and to disputes first. The value gaps came last and were never reached in five rounds.
- `gap_report` lists 1,655 gaps on the Apollo wiki: 664 unread_related, 792 unmodeled_term, and only 2 read_unused. The value gaps are buried.
- The model also puts the CSM's 12,250 lb on `CommandModule`, which the scorer counts as `value_elsewhere`.

The aspects improved, but the values that a reader of a spec sheet expects did not.

### 4. The judge

The judge caught real errors:

- the 363 ft Saturn V height being the stack, not the vehicle;
- control of the CFC camera given to one of two cards;
- a symmetric docking port on a non-androgynous system;
- the requirements belonging to a docking mechanism the model lacked.

It was also strict past the source:

- an RF port on a board with a UHF radio;
- the five docking functions that the page introduces as "specified by NASA";
- "flights = 1" for a mission type that names one flight.

On my reading, its precision was below mine in most rounds. I overruled two disputes (the C3 RF and CAN ports, OreSat r3) as reviewer, after they stalled two rounds. The loop needs that reviewer step: an unanswerable dispute otherwise heads the queue every round.

### 5. Tool defects found by running the loop

Each was fixed when found. Rounds after the fix use it; earlier rounds were re-scored only where marked.

| defect | effect | fix |
|---|---|---|
| a product slice kept a state machine whose subject module the product lacks | behaviour on optional modules impossible (Apollo r1 reverted it) | `crates/sysml-emit/src/product_line.rs`, test `crates/sysml-dsl/tests/product_line_state_on_module.rs` |
| the judge read a fact's first-recorded source | re-sourced facts judged against the old line (OreSat r1, re-run) | `judge.py` reads the current model |
| transitions, states, ports and satisfy links had no source of their own | the judge never saw behaviour; fixed port disputes never closed | `ledger.cited`: trigger, state, port usage and requirement docs |
| requirement defs with a short name (`<'ID'>`) lost their doc | satisfy links judged against the satisfier only (Apollo r4, re-run) | `gap_report.DEF` |
| the held-out scorer ignored part multiplicities as counts | "4 reaction wheels" missed | `heldout_score.py`; all rounds rescored, the old score kept as `heldout_v1` |

### 6. What the user asked, answered

> We will need you to evaluate the "quality" of the model at each iteration and compare your perceived improvement vs. the loop's own "measured" improvement.

- **The loop's measures over-report progress:** ratchet, coverage, disputes resolved. My per-round reading matched the held-out score better.
- **The loop improves the model only as far as its tools reach.** With a component finder, a full item budget and clustered disputes, the last round of each project was its best.
- **Next steps:**
  - give values their own slot per round, so the values that a reader of a spec sheet expects are not starved by the aspect priority;
  - rank `gap_report` so value gaps are not buried;
  - add a reviewer step for disputes that stall.

## Round 6: the three changes from the findings

Round 6 ran with three changes, all domain-free:

1. **A value slot.** Two of the K items are always values from `gap_report --values`, whatever the other priorities hold.
2. **Value gaps ranked first.** A new `named_value` finder lists quantities in passages anywhere in the wiki that name a model element. It reads the passage, its heading and its page title, and skips quantities the model already holds in any unit. Spec-sheet lines and cited pages rank first, by the most specific name. `--values` lists only value gaps, ahead of TBDs and sibling hints. Term matching also got faster: 55 s to 12 s on the Apollo wiki.
3. **A reviewer step.** `review.py` lists disputes the judge raised again after a fix, or that stayed open two rounds, and records a ruling: overrule or uphold. The brief tells the modeler how to treat both.

| | Apollo r6 | OreSat r6 |
|---|---|---|
| items done | 8 of 8 | 7 of 8 (the eighth declined with a reason) |
| values added | descent engine thrust and specific impulse; ascent-stage 28 V DC, 115 V AC at 400 Hz | 4 frames, 3 accelerometers, 3 gyroscopes, orbital speed |
| behaviour added | 4 actions (2 with attribution slips the judge caught) | OreSat0 mission state machine (beaconing, quiet after the comms time-out, beaconing again); first data beacon |
| disputes | both r05 disputes fixed and confirmed on re-check | the r05 dispute fixed |
| judge precision | 0.82 | 1.00 |
| held-out | 0.073 → 0.083 (values 2 → 3 of 31) | 0.314 → 0.353 (structure 3 → 4, behaviour 1 → 2) |
| my verdict | better | better |

Apollo's true values rose for the first time since round 0: 29 → 34. Its held-out value recall moved too, from 2 to 3 of 31. The rest of its held-out values belong to elements the model does not have yet: the launch escape system, the Saturn stages, the fuel cells. At two value items a round, closing them takes more rounds.

The reviewer step had nothing to rule on in round 6: every dispute was fixed within a round. It matters when fixes stall, as the C3 port disputes did in OreSat rounds 2-3.

Two more tool fixes came out of round 6:

- **The ratchet missed fixes that keep a fact's key.** Rewording an element's doc or changing a port's direction leaves the key alone, so the ratchet did not count it as a fix. It now also compares the emitted definition of the fact's subject. Both Apollo r6 fixes were marked by hand, then re-checked by the judge and confirmed.
- **`--values` listed open TBDs as high as stated values.** Stated values now come first.
