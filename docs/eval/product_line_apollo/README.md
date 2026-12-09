# Apollo product-line eval

Does a small model, given only the modeling skill docs and `SOURCE.md` (Apollo flight
configurations), build a correct layered product line (Pattern 11)?

- `SOURCE.md`: the source text the model gets.
- `BRIEF.md`: the instructions it gets.
- `check_key.py <model.sysml> --rsysdsl <bin>`: scores the emitted model against the hand key
  (which mission type has which hardware, lint clean). Products must be named `Mission<Type>`.

Results (Haiku, 2026-12-09):

| Run | Docs | Fix rounds | Key | Notes |
|---|---|---|---|---|
| 1 | Pattern 11 as of 4295660 | 0 | 48/48 | Told D/F/G/H apart with empty "profile" parts (7 x PL004); no home for "a landing needs an LM"; asked about `excludes` sides, feature vs variant, PL006, `connect` direction. |
| 2 | + capability features, product attributes, decision notes. **Contaminated**: the notes used Apollo examples (D/F/G/H, lunar landing, SM instrument bay), which the `no_eval_domain_terms` guard forbids; since replaced by a neutral pump example | 0 | 48/48 | No PL notes; D/F/G/H told apart by a `destination` enum; `LunarLanding` capability feature `requires` the LM, but carried a placeholder bool to pass PL002 (docs now point to `perform`). |
| 3 | Neutral notes (pump example), e29e6e5 | 3 | 48/48 | Clean run. Fix rounds: enum attribute needs `Default`, `duplicate_part_shape` -> abstract stage base, then connects needed `port(redefines)` (both now in ERRORS.md). SIM bay as a feature (key accepts either). LM as one module (source gives one mass). |

This folder lives under `docs/` on purpose: the `no_eval_domain_terms` guard keeps eval subjects out of
what the modeling agent reads (the skill, `tools/`, the library), so the eval measures the docs, not
recall of its own answers. Re-run run 2 against the neutral notes before trusting its numbers.
