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

This folder lives under `docs/` on purpose: the `no_eval_domain_terms` guard keeps eval subjects out of
what the modeling agent reads (the skill, `tools/`, the library), so the eval measures the docs, not
recall of its own answers. Re-run run 2 against the neutral notes before trusting its numbers.
