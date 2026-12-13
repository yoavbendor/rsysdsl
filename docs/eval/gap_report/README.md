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

## Next

1. A fill mode in the loop: take the top N gaps, one short task each (the gap, its evidence, the elements it
   names), gates as at finish, and an outcome log so a gap found "not in the sources" is not searched again
   until a source changes.
2. Score that on the same runs: does filling the queue raise the key / golden-value scores, at what cost.
3. The weak spots above: per-kind quotas instead of one merged scale (open TBDs can fill the top 20), and a
   noise filter for the read_unused tail (dated posts).
