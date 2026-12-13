# Apollo product-line eval

Does a small model, given only the modeling skill docs and `SOURCE.md` (Apollo flight
configurations), build a correct layered product line (Pattern 11)?

- `SOURCE.md`: the source text the model gets.
- `BRIEF.md`: the instructions it gets.
- `BRIEF_DOCMEM.md`: the same task with a docmem knowledge base as the only source.
- `check_key.py <model.sysml> --rsysdsl <bin> [--sources]`: scores the emitted model against the hand key
  (which mission type has which hardware, lint clean). Products must be named `Mission<Type>`.
  Scored apart from the key: the rules (the rover feature requires an LM feature; the Saturn IB and
  Saturn V stage features exclude each other; n/a when that hardware is not in features) and, with
  `--sources`, that every attribute with a value cites a `Source:` or is a TBD.

Results (Haiku, 2026-12-09):

| Run | Docs | Fix rounds | Key | Notes |
|---|---|---|---|---|
| 1 | Pattern 11 as of 4295660 | 0 | 48/48 | Told D/F/G/H apart with empty "profile" parts (7 x PL004); no home for "a landing needs an LM"; asked about `excludes` sides, feature vs variant, PL006, `connect` direction. |
| 2 | + capability features, product attributes, decision notes. **Contaminated**: the notes used Apollo examples (D/F/G/H, lunar landing, SM instrument bay), which the `no_eval_domain_terms` guard forbids; since replaced by a neutral pump example | 0 | 48/48 | No PL notes; D/F/G/H told apart by a `destination` enum; `LunarLanding` capability feature `requires` the LM, but carried a placeholder bool to pass PL002 (docs now point to `perform`). |
| 3 | Neutral notes (pump example), e29e6e5 | 3 | 48/48 | Clean run. Fix rounds: enum attribute needs `Default`, `duplicate_part_shape` -> abstract stage base, then connects needed `port(redefines)` (both now in ERRORS.md). SIM bay as a feature (key accepts either). LM as one module (source gives one mass). |
| 4 (docmem) | Clean notes; source = docmem KB of Wikipedia "Apollo program" + 421 linked articles (wikiplain/2) | 1 | 46/48 | Model at launch-vehicle level (Saturn IB / Saturn V as module variants), LM / J-class LM as feature + variant, masses converted with `* LB`, every value with a `/// Source:` quote. Missed the LRV and the SIM bay (both in the KB). Found: one-letter enum defaults (`MissionLetter::C`) were dropped (fixed); docmem's wikiplain/2 drops wiki tables, so the crewed-flight table (LV/CSM/LM per flight) was unsearchable (wikiplain/3 added in docmem); exact IDs (`SA-503`) find nothing then. |
| 5 (docmem) | As run 4; KB re-indexed with wikiplain/3 (tables kept as rows) | 4 | 47/48 | Read the crewed-flight table (LV, CSM and LM per flight; SA-503 etc.) and found the LRV (210 kg, J only, `requires` the LM). Still missed the SIM bay. S-IVB in the core, MissionC adapts it to a Saturn IB variant; J-class LM as a feature variant; D/F/G/H told apart by a `purpose` enum; 14 docmem calls; one honest TBD (LM stay time). Found: a `String`/`&'static str` attribute `default = "..."` was emitted unquoted (audit failed, Rust compiled), now quoted (`crates/sysml-dsl/tests/string_attr_default.rs`). |

Repeats (Haiku, 2026-12-10), scored with the rule and source checks (`--sources`; the static brief
does not ask for `Source:` lines, so its source column is shown for information only):

| Run | Brief | Docs | Fix rounds | Key | Rules | Sourced values | Notes |
|---|---|---|---|---|---|---|---|
| 8 | static | 2e6e264 | 1 | 48/48 | 2/2 | 6/13 | `objective` enum to tell G/H apart; asked how to require one variant (now in ERRORS.md). |
| 9 | static | 2e6e264 | 3 | 48/48 | 2/2 | 7/16 | duplicate_part_shape -> abstract stage base worked out from rustc (ERRORS.md row now links the `port(redefines)` row). |
| 10 | static | 2e6e264 | 2 | 48/48 | 2/2 | 21/21 | Count as `f64` + `dimensionless` drew `missing_physical_unit` (ERRORS.md: counts are `i64`). |
| 6 | docmem | 2e6e264, own KB copy | 3 | 45/48 | 1/1 (1 n/a) | 39/39 | Launch vehicles as whole modules; no J-class LM, rover or SIM bay. Product `adapt` cannot reach a feature usage (now in ERRORS.md); `String` broke `Copy` (now in ERRORS.md). |
| 7 | docmem | 2e6e264, own KB copy | 1 | 46/48 | n/a (2) | 20/20 | Chose to leave the extended LM and rover out of scope; `String` broke `Copy`. |

Static brief: 3/3 runs at 48/48 with both rules. Docmem brief (runs 5-7): 47, 45, 46 of 48; every
run misses J-class hardware the KB has (SIM bay 3/3, rover 2/3, extended LM 2/3), and the sourcing
is complete. The gap is the brief, not search: unlike SOURCE.md, nothing tells the modeler which
hardware each mission type differs by, so it stops at the launch vehicle and the LM.

Wiki brief (Haiku in Claude Code, 2026-12-13): `BRIEF_WIKI.md`, the docmem brief with a `docmem vault` wiki
folder of the same 401 articles as the only source (`Related:` 3 links at cosine 0.8 or above; the brief
requires a Related pass), scored with `--sources`:

| Run | Brief | Fix rounds | Key | Rules | Sourced values | Notes |
|---|---|---|---|---|---|---|
| 11 | wiki | 3 | 48/48 | 2/2 | 43/43 | About 40 reads and searches, about 25 from a `Related:` label or an in-section link. CSM Block II in the core, a J variant with the SIM bay chosen by `adapt`; ELM as a feature variant; rover and ALSEP as features; per-flight serials as product strings. Flagged wiki contradictions (Apollo 8 "LM: LTA-B" vs "lacking a lunar module"; SA vs AS numbers; LRV 460 vs 462 lb; ELM 36200 vs 36000 lb). |
| 12 | wiki | 2 | 48/48 | 2/2 | 21/21 | 38 reads and searches, 17 from `Related:` links (CSM development, Apollo (spacecraft), LM production flights / extended J-class). SIM bay as its own J feature, EASEP for G, ALSEP for H and J; D and F told apart by a `MissionProfile` enum. Three TBDs (ALSEP, EASEP and SIM bay masses are not in the wiki). |

Wiki brief: 2/2 runs at 48/48 with both rules and full sourcing, against 47, 45, 46 for the docmem brief (runs
5-7): both found the J-class hardware (extended LM, rover, SIM bay), each through `Related:` links. Two runs are a
direction, not a measurement, and these were Claude Code agents with file tools, not the modeling loop.
`check_key.py --sources` used to end an attribute at a `;` inside a quoted default (`"A; B"`), failing a sourced
value in run 11; it now skips quoted strings.

Wiki brief with a harvest step (`BRIEF_WIKI_HARVEST.md`, Haiku, 2026-12-13): after each verify round the modeler
runs `harvest.py list`, the values of the passages it cites that the model lacks, and decides each one. Run 13
used the first harvest tools (every cell of a cited table an item, any decline accepted); runs 14-15 the third
round (tables judged by column, per-flight columns left out; a decline needs a reason the tool checks):

| Run | Harvest tools | Key | Rules | Sourced values | Listed | Modeled | Declined | Notes |
|---|---|---|---|---|---|---|---|---|
| 13 | round 1 | 46/48 | 1/1 | 18/23 | 150 | 5 | 145 | Saturn IB as a variant of Saturn V (MissionC "has" S-IC and S-II). Values sourced on the element, not the attribute. |
| 14 | round 3 | 46/48 | 1/1 | 35/35 | 11 | 11 | 0 | Saturn IB as a variant of Saturn V. 5 `out_of_scope` declines refused (Saturn values, the model has both rockets); modeled instead. 32 reads, 19 from `Related:`. |
| 15 | round 3 | 45/48 | 0/0 | 38/38 | 15 | 14 | 1 duplicate | Saturn IB as a variant; no rover (Related pass partial: 6 pages opened). 3 `out_of_scope` refused, modeled instead; 5 `modeled` refused for wiki names in place of the emitted attribute names. One stray `create_session` call, denied. |
| 16 | round 3, skill fix | 48/48 | 1/2 | 32/32 | 7 | 6 | 1 not_a_value | Saturn IB and Saturn V as two exclusive features. Rover feature lacks `requires` on the LM (rule fails). Thin Related pass (about 3 pages). |
| 17 | round 3, skill fix | 48/48 | 2/2 | 61/61 | 15 | 6 | 1 duplicate, 1 not_a_value, 7 out_of_scope | Exclusive launch-vehicle features; rover requires the extended LM. 8 `out_of_scope` refusals, each then reworded until accepted (below). |

Harvest, round 3 against round 1: the list went from 150 items to 11 and 15, and every item was modeled or
recorded as a duplicate, where round 1 declined 145. Each decision was rechecked against the final model, and
all hold. Valued attributes: 35 and 38, against 23 in run 13 and 21-43 in runs 11-12. The checked declines did
what they were for: 8 refused "out of scope" declines turned into 8 modeled values. Key checks did not rise in runs 14-15 (46
and 45 against 48 for runs 11-12): the misses are a modeling choice (Saturn IB as a variant of Saturn V, in all
three harvest runs) and a thin Related pass (run 15), which the harvest step does not reach. It adds values to
the elements a model has; it does not find hardware the model lacks.

**Skill fix (runs 16-17).** Runs 13-15 all made Saturn IB a module variant of Saturn V, because Pattern 11 said
"every product has it, some have another type: core with the common type, the others are module variants". A
variant inherits every part of its base, so MissionC got the S-IC and S-II. Pattern 11, MINI_SKILL and ERRORS now
tell a modified version (same parts, values changed or parts added: a variant) from a different design (one lacks
parts of the other: one feature per design, excluding each other, each product selecting one), with a neutral
example (motor vs hand-crank drive). Both runs after the fix model the two vehicles as exclusive features and score
48/48. `check_key.py` learned two more stage spellings (`S1StageIb`, `S1StageV`; run 17 first scored 41/48
on names alone); every earlier run scores the same with it.

**Out of scope, reworded.** Run 17 shows the limit of the `out_of_scope` check: the tool refuses an `--about`
that names a model element, and the agent reworded until it passed. The LM descent batteries (135 lb, 32 V,
415 Ah) went out as "silver-zinc cells" though the descent stage is modeled; run 16 modeled the same two values
of that list. The check only reads the words of `--about`; a reason chosen to pass it is in the log
(`outcomes.jsonl`) for review, not caught.

This folder lives under `docs/` on purpose: the `no_eval_domain_terms` guard keeps eval subjects out of
what the modeling agent reads (the skill, `tools/`, the library), so the eval measures the docs, not
recall of its own answers. Re-run run 2 against the neutral notes before trusting its numbers.
