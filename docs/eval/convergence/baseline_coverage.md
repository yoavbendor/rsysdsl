# Coverage baseline (2026-12-13)

`tools/modeling_loop/coverage.py` on every model of the earlier evals, profile `balanced`. A cell is the share of
(element, question) pairs the model answers (filled or TBD). `-`: no element of that kind to ask.

| model | elements | score | structure | values | interfaces | behaviour | requirements | product_line |
|---|---|---|---|---|---|---|---|---|
| apollo_wiki_1 | 22 | 43% | 65% | 93% | 0% | 0% | 0% | 100% |
| apollo_wiki_2 | 27 | 48% | 64% | 100% | 26% | 0% | 0% | 100% |
| apollo_wiki_h1 | 26 | 43% | 62% | 72% | 22% | 0% | 0% | 100% |
| apollo_wiki_h2 | 20 | 51% | 67% | 100% | 40% | 0% | 0% | 100% |
| apollo_wiki_h3 | 18 | 44% | 67% | 100% | 0% | 0% | 0% | 100% |
| apollo_wiki_h4 | 26 | 44% | 63% | 100% | 0% | 0% | 0% | 100% |
| apollo_wiki_h5 | 34 | 41% | 59% | 87% | 0% | 0% | 0% | 100% |
| ap_dm1 | 19 | 53% | 72% | 100% | 46% | 0% | 0% | 100% |
| ap_dm2 | 14 | 51% | 73% | 100% | 33% | 0% | 0% | 100% |
| ap_dm3 | 25 | 53% | 67% | 100% | 53% | 0% | 0% | 100% |
| ap_dm4 | 19 | 53% | 74% | 100% | 46% | 0% | 0% | 100% |
| ap_dm5 | 18 | 52% | 71% | 100% | 42% | 0% | 0% | 100% |
| ap_wk1 | 16 | 51% | 73% | 100% | 33% | 0% | 0% | 100% |
| ap_wk2 | 17 | 50% | 71% | 100% | 27% | 0% | 0% | 100% |
| ap_wk3 | 14 | 51% | 73% | 100% | 33% | 0% | 0% | 100% |
| ap_wk4 | 17 | 51% | 75% | 100% | 33% | 0% | 0% | 100% |
| ap_wk5 | 21 | 52% | 71% | 100% | 38% | 0% | 0% | 100% |
| ap_wr1 | 17 | 50% | 71% | 100% | 27% | 0% | 0% | 100% |
| ap_wr2 | 22 | 52% | 71% | 100% | 38% | 0% | 0% | 100% |
| os_dm1 | 23 | 31% | 52% | 35% | 0% | 0% | 0% | 100% |
| os_dm2 | 28 | 38% | 63% | 32% | 30% | 0% | 0% | 100% |
| os_dm3 | 21 | 53% | 56% | 100% | 61% | 0% | 0% | 100% |
| os_wk1 | 35 | 49% | 51% | 35% | 95% | 0% | 14% | 100% |
| os_wk2 | 30 | 50% | 54% | 45% | 83% | 0% | 18% | 100% |
| os_wk3 | 33 | 49% | 82% | 39% | 73% | 0% | 0% | 100% |

What it shows:
- **Behaviour is 0% on all 25 models**: no action, state machine or sequence anywhere. Requirements: 0% except
  two OreSat models. The briefs never asked for either; the coverage report is the first thing that does.
- **Interfaces vary** from 0% to 95% between runs of the same brief: some modelers draw ports, others none.
- **Values are a presence check**: one sourced value answers "what values do the sources state". How many is the
  ledger's and the gap report's business; this fraction only says which elements have none.
- **Coverage is not quality**: apollo_wiki_h4 (48/48 key checks) scores 44%, below docmem runs (50-53%) that miss
  key hardware. Coverage measures how much of the language a model uses, not whether what it says is true or
  attributed right; that is why the loop pairs it with a truth check, a judge and a held-out fact set.
