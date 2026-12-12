# docmem CLI vs a linked markdown wiki, as the modeling loop's knowledge base

Question: is a plain folder of linked markdown pages (every text rendered, every link written in) easier for the
modeling loop to research than docmem's CLI (`find` / `read` / `trace` / `outline`)?

Same loop, same model (Haiku 5.5), same goal, same scope, product-line mode (`--product-line on`), 40 steps.
Only the knowledge-base tools differ:

| mode | tools | citation |
|---|---|---|
| docmem | `run_docmem` (`find --scope`, `read H1`, `trace`, `outline`, `next-fact`) | `<section path> (line N)` |
| wiki | `wiki_list`, `wiki_read` (line-numbered; takes `Page#Heading`), `wiki_grep` (regex) | `<file.md> (line N)` |

The wiki is `docmem export` + `docmem vault --related 5 --min-sim 0.75`: one page per document, every section
verified on export, source links as `[[Page#Heading]]`, and under each section a `Related:` line to the 5 most
similar sections of other documents (stored vectors, no embedding). It is written to `/dev/shm` (RAM only), built
once per corpus and reused by its runs.

```sh
bash build_wiki.sh oresat                    # or apollo: export + vault into /dev/shm/wiki/<corpus>
bash run.sh <id> <oresat|apollo> <docmem|wiki>
python summarize.py <id>...                  # steps, KB calls, cost
python ../product_line_oresat/compare.py golden <id>... --rsysdsl <bin>
python ../product_line_apollo/check_key.py <crate>/target/model.sysml --rsysdsl <bin> --sources
```

Corpora: OreSat (9 documents in scope `oresat`: 6 oresat.org pages, 3 `cards.csv`; 48 sections; wiki builds in
<1 s). Apollo (401 English Wikipedia articles linked from "Apollo program", `wikiplain/3`, scope = all;
6,868 sections; wiki 34 MB, 16,518 Related links, built in 1 m 44 s; its link check finds 2 broken links of
106,713, both older vault edge cases).

## OreSat (2026-12-12), scored against cards.csv and the golden model

| run | mode | finished | card F1 | placement /10 | feature products /4 | OreSat1 variants /3 | golden values /8 | valued attrs | sources | TBDs | KB calls | steps | cost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| os_dm1 | docmem | yes | 1.0 | 10 | 4 | 0 | 4 | 7 | 8 | 6 | 12 | 18 | $0.55 |
| os_dm2 | docmem | yes | 1.0 | 4 | 4 | 0 | 4 | 9 | 10 | 4 | 15 | 21 | $0.67 |
| os_dm3 | docmem | yes | 1.0 | 10 | 4 | 0 | 6 | 9 | 10 | 5 | 19 | 16 | $0.49 |
| os_wk1 | wiki | yes | 1.0 | 10 | 4 | 3 | 6 | 12 | 31 | 2 | 17 | 26 | $0.83 |
| os_wk2 | wiki | yes | 1.0 | 10 | 4 | 3 | 5 | 11 | 14 | 5 | 14 | 19 | $0.71 |
| os_wk3 | wiki | yes | 1.0 | 10 | 4 | 3 | 5 | 12 | 14 | 2 | 18 | 26 | $0.90 |

- **The wiki runs model OreSat1's MCX-N cards in 3/3 runs; the docmem runs in 0/3.** Each wiki run read the three
  `cards.csv` pages whole in its first steps (the processor column is where MCX-N is), then the three satellite
  pages, then grepped for units. The docmem runs reached the CSV rows through `find` hits.
- The wiki runs set more sourced values (11-12 valued attributes against 7-9; golden values 5-6 against 4-6) and
  fewer TBDs, at about 40 % more cost ($0.81 against $0.57 a run: whole pages make bigger prompts) and more steps.
- os_dm2 put only ADCS in the core (placement 4/10); every other run places all ten card kinds as the golden model.

## Apollo (2026-12-12), scored against the hand key (48 checks)

| run | mode | finished | key /48 | rules | sourced values | missed | KB calls | steps | cost |
|---|---|---|---|---|---|---|---|---|---|
| ap_dm1 | docmem | yes | 45 | 2 n/a | 21/21 | J-class LM, LRV; extra product `MissionProduct` | 13 | 29 | $0.85 |
| ap_dm2 | docmem | no (stuck, see below) | 42 | 2 n/a | 0/0 | J-class LM, LRV, SIM bay; MissionC with S-IC/S-II; PL008 | 9 | 19 | $0.49 |
| ap_dm3 | docmem | yes | 45 | 2 n/a | 16/16 | J-class LM, LRV; extra product `CrewedMission` | 17 | 30 | $0.84 |
| ap_wk1 | wiki | yes | 45 | 2 n/a | 17/17 | J-class LM, LRV, SIM bay | 14 | 33 | $0.91 |
| ap_wk2 | wiki | yes | 44 | 0/1 (rover feature does not require the LM) | 24/24 | J-class LM, SIM bay; MissionC with S-IC/S-II | 27 | 38 | $1.16 |
| ap_wk3 | wiki | no (stuck, see below) | 42 | 2 n/a | 0/0 | J-class LM, LRV, SIM bay; MissionC with S-IC/S-II; PL008 | 19 | 21 | $0.66 |

- **No difference on Apollo:** mean key 44.0 (docmem) against 43.7 (wiki), 2/3 finished in each mode. Every run in
  both modes misses J-class hardware the knowledge base has (as in runs 5-7 of `../product_line_apollo`): the goal
  does not say which hardware the mission types differ by. The wiki found the LRV once (ap_wk2), docmem the SIM bay
  twice (ap_dm1, ap_dm3).
- The wiki runs found their way by page names: `List of Apollo missions.md` (the crewed-flight table), then
  `Apollo command and service module.md`, `Apollo Lunar Module.md`, `Saturn V.md`, `Saturn IB.md`, with
  `wiki_grep` limited to one page for masses.

## Links: unused

In the six wiki runs (OreSat and Apollo) **no run followed a `[[link]]` or a `Related:` line**. They listed the root,
read the index page or chose pages by file name, read pages whole or in line ranges, and grepped. On these two
corpora, the dense linking costs prompt tokens (each `Related:` line is part of every page read) and buys nothing
measurable. What helped on OreSat is reading whole pages (all CSV rows at once) and exact `grep`; neither needs the
links.

## The stuck runs (both modes, one each)

ap_dm2 and ap_wk3 ended the conversation at step 19/21 without finishing: during the skeleton phase values are
refused, so D/F/G/H/J (same hardware, different flight counts) are identical products, and lint `PL008` refuses
identical products, so the skeleton can never pass. The model said so and stopped. This is a loop/lint conflict
(the PL008 fix hint suggests product attributes, which the skeleton gate turns into TBDs), not a knowledge-base
issue; not fixed here, to keep the comparison on one loop version.

## Small things seen

- Models sometimes call `wiki_read` on a crate file (`products.rs`) or pass a regex as `wiki_grep`'s path
  (`Apollo 1[56].md`); both return an error and the model moves on.
- Total cost of this comparison: about $9 (12 runs and a 4-step smoke run).

## Verdict

On the product-line task, the wiki is at least as good as docmem's CLI: better on OreSat (complete OreSat1 variants
in every run, more sourced values), equal on Apollo, for about 20-40 % more tokens. The gain comes from plain file
reading and `grep`, not from the links: with 3 runs a mode this is a direction, not a measurement.
