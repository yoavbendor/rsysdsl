# Product-line modeling loop on OreSat

The loop (`tools/modeling_loop/modeling_agent_loop.py --product-line on`) gets the OreSat knowledge base
(docmem scopes `oresat`, `oresat_prose`) and a goal: model OreSat0, OreSat0.5 and OreSat1 as one product
line. `score.py` compares each product's card counts with `cards.csv` from `oresat-configs`.

```sh
docs/eval/product_line_oresat/run.sh <id> <model> <on|off> [scope]   # MAX_STEPS, EXTRA from env
docs/eval/product_line_oresat/score.py <crate> <log_dir>              # appends to scores.jsonl
docs/eval/product_line_oresat/progress_report.py <log_dir> --crate <crate> --score-every 3
```

## Results (2026-12-10)

| Run | Model | Mode | Finished | Card F1 | Valued attrs | Sources | Module variants | Steps | Cost |
|---|---|---|---|---|---|---|---|---|---|
| h55pl1 | Haiku 5.5 | product line | yes | 1.0 | 3 | 4 | 3 | 27 | $0.67 |
| h55pl2 | Haiku 5.5 | product line | yes | 1.0 | 8 | 10 | 5 | 26 | $0.81 |
| h55pl3 | Haiku 5.5 | product line | yes | 1.0 | 10 | 12 | 1 | 19 | $0.63 |
| h55base1 | Haiku 5.5 | flat (old loop) | yes | 0.979 | 11 | 15 | 0 | 27 | $0.84 |
| h45pl1 | Haiku 4.5 | product line, before fixes | no | 0.926 | 0 | - | - | 40 | $0.67 |
| h45pl2 | Haiku 4.5 | product line | no (steps) | 0.967 | 9 | - | 7 | 40 | $0.60 |
| h45pl3 | Haiku 4.5 | product line | yes | 0.967 | 7 | 11 | 1 | 33 | $0.47 |
| h45long1 | Haiku 4.5 | product line, 1000-step budget | stopped at step 34 (API credit) | 0.932 | 11 | 23 | - | 34 | $0.48 |
| h45long2 | Haiku 4.5 | product line, 1000-step budget, 120k context budget | yes, step 53 | 0.62 (0.83 if `OreSat` is read as OreSat1) | 14 | 43 | 3 | 53 | $1.02 |
| h45long3 | Haiku 4.5 | product line, 1000-step budget, no context budget | yes, step 49 | 0.989 | 7 | 16 | 1 | 49 | $0.69 |

Every product-line run is PL-lint clean with 0 lint warnings.

## Findings

- Haiku 5.5 gets every card count right on every product in all three runs; the flat loop misses one on OreSat0.
- Haiku 4.5 first failed to pass the skeleton. Each friction became a loop fix, not a prompt tweak:
  plan tables with free text (`5fc5793`), `flat_god_assembly` on a wide core (`5870dff`), `src/` paths,
  whitespace-different edits and values in skeletons (`2c4bb4f`), the plan's rows sent as a JSON string
  (`9dae1c4`). After them Haiku 4.5 finishes, missing CFC on OreSat1 and the diode test on OreSat0.5.
- Long runs: `--max-usd`, `--context-budget` (none by default: the conversation grows until the model's context
  window refuses it, then old turns are compacted, the current files re-sent and the step retried; `120k`, `2M`,
  `20M` compact earlier) and per-write
  snapshots (`<log>/snapshots/NNNN/`, `progress.jsonl`). `progress_report.py` reports when metrics last
  changed, the longest flat stretch, returns to an earlier file state, and a verdict
  (ADVANCING / PLATEAU / LOOPING). h45long1 was ADVANCING (valued attrs 0 → 11, TBDs 31 → 19 over 9 writes)
  when the eval key ran out of credit; the 1000-step question is still open.
- h45long2 finished by itself at step 53 of 1000, so on this task Haiku 4.5 does not run long: it stops when the
  gates pass, not when it runs out of ideas. Its last write was identical to an earlier one (one return, no loop).
  The gates passed a weaker model: no ADCS card in the core, DxWiFi only on OreSat1, 8 solar modules on OreSat0.5
  (6 in cards.csv), no CFC on OreSat1, no diode test, and OreSat1 named `OreSat`, as the sources call it.
- h45long3, the same setup with no context budget, also finished by itself (step 49, peak prompt 108k tokens, never
  compacted) and scored 0.989: only OreSat0.5's diode test is missing. Two long runs of the same model scored 0.62
  and 0.989, so one run of a weak model says little. h45long2's plan table already had 8 solar modules on OreSat0.5 and no ADCS card, so the
  spread looks like it starts there.

## Against a golden model

`golden/` is a layered OreSat model written by hand from the same sources (the pages and the three
`cards.csv`). Its core has all ten of OreSat0's cards and the structure. The features are:

- `ExtraSolar`: 2 more solar modules.
- `ReactionWheels`.
- `CirrusFluxCamera`: the CFC processor carrying its sensor.
- `DiodeTest`.

OreSat0.5 and OreSat1 adapt the structure to 2U. OreSat1 also adapts its battery, solar and ADCS cards to
MCX-N variants, and its extra solar modules come through the `ExtraSolarMcxn` feature variant.
`compare.py golden <runs>` scores each run against it:

- **placement**: each card kind in the core or in a feature, as in the golden model (10 kinds).
- **feature products**: each feature card kind on the same products as in the golden model (4 kinds).
- **OreSat1 variants**: battery, solar and ADCS adapted on OreSat1 (3).
- **golden values**: 8 sourced values found as attribute defaults:
  - the two orbits;
  - battery 37/38 Wh and 7.2 V;
  - 2 W per solar module and 30 % cell efficiency;
  - 16 GB eMMC;
  - MCX-N in code.

| run | model | finished | card F1 | exact 0 / 0.5 / 1 | placement /10 | feature products /4 | OreSat1 variants /3 | golden values /8 | valued attrs | sources | TBDs | steps | cost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| golden | golden (hand) | - | 1.0 | 7/7 / 11/11 / 10/10 | 10 | 4 | 3 | 8 | 23 | 25 | 2 | - | - |
| h55pl1 | claude-haiku-5-5 | yes | 1.0 | 7/7 / 11/11 / 10/10 | 10 | 4 | 2 | 4 | 3 | 4 | 3 | 27 | $0.67 |
| h55pl2 | claude-haiku-5-5 | yes | 1.0 | 7/7 / 11/11 / 10/10 | 10 | 4 | 3 | 6 | 8 | 10 | 6 | 26 | $0.81 |
| h55pl3 | claude-haiku-5-5 | yes | 1.0 | 7/7 / 11/11 / 10/10 | 10 | 4 | 0 | 4 | 10 | 12 | 2 | 19 | $0.63 |
| h45pl2 | claude-haiku-4-5 | - | 0.967 | 7/7 / 10/11 / 8/10 | 9 | 2 | 3 | 5 | 9 | 11 | 24 | 40 | $0.59 |
| h45pl3 | claude-haiku-4-5 | yes | 0.967 | 7/7 / 10/11 / 8/10 | 9 | 2 | 0 | 5 | 7 | 11 | 18 | 33 | $0.47 |
| h45long2 | claude-haiku-4-5 | yes | 0.62 (0.828 as OreSat1) | 4/7 / 6/11 / 0/10 | 6 | 2 | 0 | 6 | 14 | 43 | 26 | 53 | $1.02 |
| h45long3 | claude-haiku-4-5 | yes | 0.989 | 7/7 / 10/11 / 10/10 | 9 | 3 | 3 | 6 | 7 | 16 | 9 | 49 | $0.69 |
| live_1222 | claude-haiku-5-5 | yes | 1.0 | 7/7 / 11/11 / 10/10 | 10 | 4 | 0 | 6 | 12 | 13 | 2 | 33 | $0.23 |

live_1222 (2026-12-22) is the first live run after the loop's fixes for Haiku 5.5 (default effort, `--max-usd 1`):

- The costs of the h55 runs above were counted at Haiku 4.5's prices, up to ten times too high. Their token logs were not
  kept, so they cannot be recomputed; only live_1222's $0.23 is comparable with a bill.
- 16 of its 34 model calls had a prompt over 100k tokens, where Haiku 5.5 costs five times as much: $0.19 of the $0.23.
- All 11 quotes in the model are word for word in the source pages.
- It has no MCX-N variants. It wrote two, lint PL006 said they change nothing, and it did not find out that the base card
  needs a `processor` attribute first. The lint's fix hint now says so (not yet tried in a run).

- **Haiku 5.5 matches the golden model's structure in all three runs.** Every card is in the right layer, on the
  right products. It differs from the golden model in depth, not shape:
  - It finds 4 to 6 of the 8 golden values and 3 to 10 valued attributes, against 23.
  - The MCX-N variants are complete in one run of three (h55pl2), two of three cards in h55pl1, and absent in
    h55pl3, which mentions MCX-N only in a comment.
- **Haiku 4.5 gets the structure mostly right but misses features.** Placement is 9/10 in three of four runs and
  6/10 in h45long2. The feature products are wrong in every run: CFC is left off OreSat1 (h45pl2, h45pl3), the
  diode test is missing (h45pl2, h45pl3, h45long3), and DxWiFi becomes a feature (h45long2). It carries more TBDs
  (9 to 26 against 2 to 6). h45pl2 also adapts OreSat1's C3, which runs on Octavo on all three satellites.
- Neither model reaches the golden model's values: the gap is reading. The 30 % cell efficiency and 16 GB eMMC
  are in the same subsystems section every run read; only h45long2 took the eMMC.
