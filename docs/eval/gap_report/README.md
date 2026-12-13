# Gap report: what an incomplete model is missing (2026-12-13)

`tools/modeling_loop/gap_report.py <model.sysml> <wiki dir> --seen <transcript.jsonl>` lists, as one ranked
queue, what a model lacks, from the model, the wiki and the text the modeler was shown; no model calls
(8 s on the 404-page Apollo wiki). It is the sensor of a gap-filling loop: find gaps, fill the top ones under the
usual gates, record each outcome (filled, not in the sources, conflict, out of scope), repeat.

| kind | finds | example it found |
|---|---|---|
| `read_unused` | quantities in a passage the modeler saw, cited ones included, that are not in the model | OreSat: the paragraph cited for "2 watts/module" also says "30% efficient" cells |
| `table_value` | a value of a table column the model draws on that the model lacks | OreSat1's `processor: mcxn` cards |
| `product_contrast` | a name on most pages about one product's members (pages titled by the names in its doc: MissionJ "Apollo 15, 16 and 17") and few of the other products' pages, not in the model | Apollo: `SIM` (the SIM bay), `Lunar Roving Vehicle` |
| `unread_related` | unread sections the `Related:` links of cited sections point to, or that name model elements | `Apollo (spacecraft)` from the CSM page (0.93) |
| `unmodeled_term` | names frequent in cited, related or named pages, absent from the model | `Transporter-11` (OreSat0.5's launch) |
| `open_tbd` | each TBD, with the unseen passages most likely to resolve it | skeleton TBDs left open at finish |
| `sibling` | an attribute kind most siblings carry (cmMass, roverMass -> mass) missing on one | "2 of 3 products carry an altitude; OreSat1 does not" |

## Scored against the misses we know (`eval_gaps.py`)

The 18 finished loop runs of `docs/eval/wiki_vs_docmem` (12 Apollo, 6 OreSat; models re-emitted with
`emit_models.sh`). A known miss is what the run's scorer found missing: Apollo, the J-class hardware
`check_key.py` checks on MissionJ (extended LM, rover, SIM bay); OreSat, the golden values `compare.py` checks.
It is caught when a gap's subject or the passage it points to names it (an open TBD's candidate passages do
not count). Results in `results.jsonl`.

| corpus | known misses | caught in top 10 | top 30 | top 50 | top 100 |
|---|---|---|---|---|---|
| Apollo | 26 | 4 | 12 | 15 | 20 |
| OreSat | 18 | 8 | 16 | 16 | 16 |
| all | 44 | 12 | **28 (64%)** | 31 | 36 |

(After the harvest work, which narrowed names and units: 30 of 44 in the top 30.)

- OreSat: 16 of 18 in the top 30, all by `read_unused`: the values were in passages the model had read, and
  often cited for another value (the 30% cells, the 7.2 V packs, 16 GB eMMC). The two left are the MCX-N
  processor in os_dm1/dm2, where no column of the cards table is in the model.
- Apollo: the SIM bay ranks 9-15 (`product_contrast`) in 7 of 9 runs that lack it, the rover 22-39. The
  extended LM is the hard one (1 of 9 runs): the J flights' pages call it the "Lunar Module" like every other
  flight, so nothing names it apart; lower-case word pairs bring out `sim bay`, `panoramic camera`,
  `laser altimeter`, `lunar roving` but bury them in 261 pairs such as `new mexico`, so they are left out.
  ap_wk2 and ap_wk4 have no product docs naming flights, so `product_contrast` cannot run on them.
- Precision, by hand, top 20: ap_dm2 17 real (the open skeleton TBDs, a cited paragraph's 46000 lb Saturn IB
  payload, the SIM bay, the `Apollo (spacecraft)` overview); noise `type = Proposed`, `New Mexico`, one generic
  term. os_dm2 14 real; noise: distances and dates from mission-update posts (16 mi, 8,000 m, 300 kW), `CAD`.

A bug found on the way: emitting all crates through one shared cargo target dir reused the first crate's
binary (the crates share a package and bin name), so every run looked alike; `emit_models.sh` builds each
crate on its own.

## Harvest: a passage's other values, at citation and after a fill (2026-12-13)

`harvest.py list` gives the values (and with `--names`, the names) of the passages a model cites, or of the passages
a fill just cited (`--since <model before the fill>`), and their sections' passages that name a model element, each
once; `harvest.py decide` logs a decision per item (`modeled`, `out_of_scope`, ...), and a decided item is not
listed again, by `harvest.py` or by `gap_report.py --log`. `gap_report.py --since` puts the fill's items first.

Tested with Haiku agents in Claude Code (no API): `BRIEF_FILL.md`, one round of 8 gaps on an earlier run's model,
arm `plain` or `harvest` (after each fill, decide every item the fill's passages hold), scored by `compare.py`.

| round | start | arm | golden values /8 | valued attrs | notes |
|---|---|---|---|---|---|
| 1 | os_dm2 (4, 9) | plain | **7** | **18** | counted only filled gaps toward 8, so it worked 22 gaps |
| 1 | os_dm2 | harvest (`--since` bug: no items) | 6 | 13 | in effect plain |
| 1 | os_dm2 | harvest | 6 | 11 | 15 items after the first fill, 14 declined (16 GB, ARM, `3U` x4 ...) |
| 1 | os_wk1 (6, 12) | harvest (`--since` bug) | 7 | 20 | in effect plain |
| 1 | os_wk1 | harvest | 7 | 13 | 14 items, all declined (16 GB, 5.2 Ah among them) |
| 2 | os_dm2 | plain | 6 | 12 | 7.2 V, 5.2 Ah, 30% |
| 2 | os_dm2 | harvest | 6 | 12 | the same three, the 30% from a harvested item; 3 items listed |
| 2 | os_wk1 | plain | 7 | 14 | |
| 2 | os_wk1 | harvest | 7 | 13 | 3 items, all declined (37 Wh modeled, 5.2 Ah "same as 37 Wh", 3U) |

Apollo: one round on ap_dm2 (harvest arm, round 1 tools) went from 42 to 44/48 key checks, the SIM bay and the
rover both from `product_contrast` gaps; its one harvest list (36 items of the CSM construction section) was
declined whole. One first pass with `BRIEF_WIKI_HARVEST.md` (round 1 tools): 46/48 (Saturn IB as a variant of
Saturn V costs MissionC two checks), 150 items listed, 5 modeled (ELM 75 h stay, Apollo 8's 20 h in lunar orbit, the
rover's 230 kg payload, EASEP, the SLA), 145 declined.

What it shows:
- **Round 1 tools hurt.** Lists of 14-150 items, mostly noise (names; `3U` four times; `00 m` from clock times,
  `31 mi` from "31 minutes", `39A`), were declined whole, real values with them, and deciding them used the budget.
  A `--since` bug (a new quote on an already cited paragraph listed nothing) hid the items from two runs. Fixed:
  values only by default, each item once, neighbours only where they name the model, units that need a space
  and case, a 10-item list, the bug.
- **Round 2: a tie.** With an 8-gap budget the harvest arm found the same values as the plain arm, because the gap
  list already points at the same paragraphs (`read_unused`, "cited for another value"): on a gap-filling round the
  harvest step duplicates the gap report. Where it should pay is the first pass, before any gap report, and on
  fills of gaps that do not come from a value passage (a TBD, a product contrast), whose passages hold other
  values; the Apollo first pass is the case to rerun with the round 2 tools.
- **Agents decline values that belong.** 5.2 Ah was declined as "the same as 37 Wh", 16 GB as out of scope; with
  `outcomes.jsonl` they are not asked again. A decline needs a reason the next pass can check (another element
  named, a page that contradicts it), not just a label.
- Sizes: 2 to 5 runs a cell, one agent each; a direction, not a measurement.

### Round 3: tables by column, checked declines, harvest in the first pass only

- **Gap filling drops the harvest arm** (`BRIEF_FILL.md` is one arm again); harvesting stays in the first pass.
- **Tables are judged by column, not by cell** (`tables.py`). A table row is an entity and each cell a fact; a
  modeler decides a whole column at once. Rows (`Key: value;` lines, CSV JSON rows, pipe tables) map to model
  elements through the model's terms ("Apollo 15" -> the element whose doc names it), columns to attributes
  through their words, and each column is classed: *distinguishing* (one value per product, different between
  them), *constant* (the same on all), *per-row* (differs within one product: dates, crews, serials, durations).
  A cited table gives one item per distinguishing or constant column the model lacks; per-row columns are left
  out unless an attribute already names them. On the Apollo first-pass model the list goes from 89 items to 31
  (the per-flight cells of the mission, astronaut and EVA tables); every Apollo flight table's columns are
  per-row, because the J missions differ flight by flight. On OreSat the `processor` column of `cards.csv` comes
  out distinguishing (stm32 / octavo / mcxn / none by card).
- **A decline must carry a reason the tool checks** (`harvest.py decide --model`): `modeled` and `duplicate`
  name the `Element.attribute` that holds the value (it must exist, with a value, and for `modeled` the number
  must be in the model); `contradicted` names a wiki line with another value in the same unit; `not_a_value` says
  which kind (date, time, id, count, range, rank); `out_of_scope` says what the value is about and is refused when
  that names something the model has ("ALSEP deployment distance" with an ALSEP element). `not_found` and the
  bare `other_element` are gone. A false `--about` still passes; it is in the log for review.

Round 3, first pass on Apollo (`BRIEF_WIKI_HARVEST.md`, two Haiku runs; `../product_line_apollo/README.md` runs
14-15): 11 and 15 items listed (150 in round 1), 11 and 14 modeled, 1 duplicate, 0 declined. 8 `out_of_scope`
declines of Saturn values were refused and the values modeled instead. Valued attributes: 35 and 38 (23 in round
1), all sourced. Key checks: 46 and 45 of 48 (46 in round 1, 48 for the wiki brief without harvest). Both miss
MissionC's stages (Saturn IB modeled as a Saturn V variant), and one misses the rover; neither is a value the
harvest could list. Two tool fixes came out of the runs: `--item` pasted as a whole list line skipped the "number
is in the model" check (now cut to the item), and agents pass wiki names to `--element` until a refusal tells
them to use the emitted attribute names (`BRIEF_WIKI_HARVEST.md` now says so).

## Next

1. A fill mode in the loop: take the top N gaps, one short task each (the gap, its evidence, the elements it
   names), gates as at finish, and an outcome log so a gap found "not in the sources" is not searched again
   until a source changes.
2. Score that on the same runs: does filling the queue raise the key / golden-value scores, at what cost.
3. The weak spots above: per-kind quotas instead of one merged scale (open TBDs can fill the top 20), and a
   noise filter for the read_unused tail (dated posts).
