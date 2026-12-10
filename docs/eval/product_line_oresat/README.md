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
