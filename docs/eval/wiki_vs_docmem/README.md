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

## Do the `Related:` links help? (2026-12-12/13)

Three measurements (`related_eval.py`, `related_judge.py`, and runs with `--wiki-related on`, which adds a
"Related pass" to the wiki guide).

**1. Reach, from what each run read** (sections shown by its own `wiki_read` / `wiki_grep`, 65-78 sections in
4-5 pages per Apollo run). Targets = sections stating hardware every run missed (SIM bay 30 sections, LRV 211,
extended LM 16, of 43,858):

| from the sections read | new sections | in pages not opened | SIM bay / LRV / ext. LM reached | target share |
|---|---|---|---|---|
| Related, 1 hop | 171-180 | 94-97 % | 2-5 / 10-15 / 0-3 | 9-10 % |
| Related, 2 hops | 398-439 (2nd hop adds 227-259) | 94-97 % | 4-9 / 26-34 / 3-4 | 9 % |
| authored links, 1 hop | 151-154 | 97-100 % | 0-1 / 6-7 / 1 | 5-6 % |
| authored links, 2 hops | 238-243 (2nd hop adds 87-89) | 97-100 % | 0-1 / 7-9 / 1 | 4 % |

The base rate of target sections is 0.6 %: Related links lead to them 15 times more often than chance and
1.6 times more often than the links in the text. Every run had already read 1-2 SIM-bay and 3-7 LRV sections
without modeling them: part of the miss is attention, not reach.

On OreSat (9 documents) every section stating a missed golden value (30 % cell efficiency, 16 GB eMMC, 7.2 V)
was already read in every run, and Related adds 1-3 sections: there, links cannot help; the gap is extraction.

**2. Precision.** A judge (Haiku 5.5) rated 60 sampled link targets of each kind, from the sections the Apollo
runs read, as useful for the goal or not: **Related 47 %, authored 32 %** (about one standard error apart).
Authored links from the mission tables mostly go to astronauts and landing sites.

**3. Behaviour.** Unprompted, no run followed a Related link (0 of 10 wiki runs). With `--wiki-related on`
(2 Apollo runs):

| runs | key /48 | SIM bay | LRV | extended LM |
|---|---|---|---|---|
| docmem, 5 runs (ap_dm1-5) | 45, 42, 45, 43, 44 (43.8) | 3/5 | 0/5 | 1/5 |
| wiki, 5 runs (ap_wk1-5) | 45, 44, 42, 42, 44 (43.4) | 0/5 | 2/5 | 1/5 |
| wiki + Related pass (ap_wr1-2) | 44, 46 (45.0) | 0/2 | 2/2 | 1/2 |

ap_wr2 followed a two-hop Related chain: `List of Apollo missions › Crewed missions` → `Apollo program › Mission
summary` (0.92) → `Apollo Lunar Module › Production flights`, the table of the extended J-mission LMs, and modeled
the J-class LM; its 46/48 is the best Apollo run here. ap_wr1 used the pass the other way, from the hardware pages
to the mission pages (Apollo 7-17 infoboxes). Two runs: a direction, not a measurement.

**Breadth or depth?** Related links are a breadth tool: 94-97 % of what they open is in pages the run never
opened, and each hop opens more than the last (171 → 227-259), where the authored links close in on a fixed
neighbourhood (152 → 87). They never link inside a page (by design), so they do not deepen a page; the models
already do that themselves by reading pages whole and grepping. What they add is depth *on an entity across
documents*: from a mission table to the hardware article's section, or back. They help when the miss is "a page
I did not know to open" (Apollo's J-class hardware), not when it is "a value I read and did not use" (OreSat).

## PL008 skeleton fix, verified (2026-12-13)

After `6fa5362` (a skeleton failing on PL008 alone is accepted; PL008 still blocks the fill check and `finish`),
all four new Apollo runs (ap_dm4, ap_dm5, ap_wk4, ap_wk5) hit the PL008-only skeleton, and all four finished
with a clean check (key 43, 44, 42, 44).

## The stuck runs (both modes, one each)

ap_dm2 and ap_wk3 ended the conversation at step 19/21 without finishing: during the skeleton phase values are
refused, so D/F/G/H/J (same hardware, different flight counts) are identical products, and lint `PL008` refuses
identical products, so the skeleton can never pass. The model said so and stopped. This is a loop/lint conflict
(the PL008 fix hint suggests product attributes, which the skeleton gate turns into TBDs), not a knowledge-base
issue; fixed afterwards (see above).

## Small things seen

- Models sometimes call `wiki_read` on a crate file (`products.rs`) or pass a regex as `wiki_grep`'s path
  (`Apollo 1[56].md`); both return an error and the model moves on.
- Total cost of this comparison: about $9 (12 runs and a 4-step smoke run).

## The Related pass in a brief, Haiku in Claude Code (2026-12-13)

Same corpus, no API: two Haiku agents in Claude Code followed `product_line_apollo/BRIEF_WIKI.md` (the docmem
brief with the wiki folder as the only source and a required Related pass), with list/read/grep as their only
tools. Both scored **48/48** key checks, both rules, every value sourced (43/43 and 21/21), against 47, 45, 46 for
the docmem brief. 17 of 38 and about 25 of 40 reads came from `Related:` labels, and both reached the extended LM,
the rover and the SIM bay through them, the J-class hardware every docmem-brief run missed at least part of.
(The loop runs with the Related pass on, ap_rq1-3 and os_rq1-2, failed at start on a full disk and were not rerun.)

## Verdict

On the product-line task, the wiki is at least as good as docmem's CLI: better on OreSat (complete OreSat1 variants
in every run, more sourced values), equal on Apollo, for about 20-40 % more tokens. The gain comes from plain file
reading and `grep`; the links pay off only when the model is told to follow them (see the Related pass above): with 3 runs a mode this is a direction, not a measurement.
