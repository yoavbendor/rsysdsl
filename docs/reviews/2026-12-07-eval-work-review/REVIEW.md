# Review: Antigravity's "evaluate good models" work in rsysdsl (PRs #43–#47, origin/main ae284e4)

## Verdict: approve with required changes

The infrastructure is worth keeping: the `rsysdsl review` dossier, the Model Atlas, findings with fix hints, the lift/roundtrip Tier 1+2, and the loop's review gate. All 254 workspace tests and the Python tests pass.

There are two blockers:

1. **The benchmark is circular.** Its ground truth is the `rsysdsl review` output, and the with_review mode is scored on copying that output. So the reported "100% verdict accuracy / 0.955 F1" measures copying. It does not measure evaluation quality.
2. **The review has false positives on correct models, and the new loop gate makes them actionable.** The flagship `apollo11-model` example gets NEEDS_FIXES, and 4 of its 4 `unperformed_action` findings are false. The loop then forces needless fix rounds on a good model.

## Confirmed bugs (repro files are in `repros/`)

| # | Severity | Bug | Repro |
|---|---|---|---|
| 1 | High | `--ignore` also suppresses **errors**, and it does so before the verdict is computed. `--ignore orphan-requirement` turns FAIL into PASS (rc 0), and the dossier doesn't say anything was suppressed. | `rsysdsl review --files defect_orphan_req.sysml --ignore orphan-requirement` |
| 2 | High | `unperformed_action` false positives. It counts only `perform`. It misses ActionDef sub-actions, state `do` actions and `refines`. All 4 findings on apollo11-model are false. | `fp_subaction.sysml`, `examples/apollo11_model` |
| 3 | Med | `unused_definition` false positives. A port def used only on a nested part (depth ≥2) is flagged. So is an item def used only as a flow payload. Attribute types are not walked either. | `fp_nested_port.sysml`, `fp_flow_item.sysml` |
| 4 | Med | `unconnected_port` reports "0 connections" when parts are linked by `flow`. | `fp_flow_item.sysml` |
| 5 | Med | An untyped port (`port p;`, which is valid SysML) round-trips to an empty `type_name`. The new macro `untyped` flag plus `emit_port_usage` then emit `port p : `, so the audit warns "unresolved reference ``" and the verdict is NEEDS_FIXES. roundtrip-check still says fidelity_ok. | `untyped_port.sysml` |
| 6 | Med | With `--files`, finding locations point at the internal re-emitted text (`x.sysml.sysml:line:col`, a doubled extension with wrong lines), and `package` holds the file path. | any `--files` run |
| 7 | Med | The loop gate treats the info codes `unperformed_action`, `unused_definition` and `unconnected_port` as actionable. Combined with bugs 2–4, correct models get up to 2 forced fix rounds. | `modeling_agent_loop.py` `_CROSS_VIEW_INFO_CODES` |
| 8 | Med | Loop latent bugs: | `run_review_dossier` |
|   |     | (a) `target/{crate}.sysml` is emitted only if it is missing, but `check` writes `target/{package snake}.sysml`, so the review can run on a **stale** file; | |
|   |     | (b) an empty markdown output silently passes even when there are actionable findings; | |
|   |     | (c) a review failure raises RuntimeError and crashes the loop; | |
|   |     | (d) findings left after 2 tries are not logged; | |
|   |     | (e) `_rsysdsl_bin` picks the newest binary by mtime, which can be a build from another branch. | |
| 9 | Med | Seeded defects aren't graded. `defect_unconnected_ports` and `defect_unperformed_action` get verdict **PASS**. The unresolved supertype typo (`:> PumpPlatfrom`) only gets NEEDS_FIXES, not FAIL. 3 of the 5 `expected_codes` use names that don't exist (orphan_requirement vs `orphan-requirement`, duplicate_parts vs `duplicate_part_shape`, validation_error vs `openmbee:warning:model_ref`), and they are never scored anyway. | `defect_*.sysml` |
| 10 | Low | Fidelity blind spots: | `compare.rs`, `roundtrip_harness.py` |
|    |     | `compare` ignores interface abstract/specializes and port-def items, so codegen's forced `abstract` and its "symmetric" port defs are invisible; | |
|    |     | Tier 2 checks only validity, not fidelity; | |
|    |     | `diff_imports` exempts extra `ScalarValues::*`/`SI::*` imports. | |
| 11 | Low | A large rustfmt reformat is mixed into feature commits (part.rs, codegen, compare, lift). This hides real changes such as the `untyped` flag. | git log |

## Methodology issues in the small-model benchmark

- Ground truth is the tool's own output (`gt_review`). The with_review prompt also says "never override PASS/FAIL" (EVAL_SKILL.md), so the LLM is told to copy.
- The raw mode is scored against rsysdsl code names that the model can't know. Element matching is a lenient substring match (`elem in ce or ce in elem`), and `fix_grounded_rate` is just precision under another name.
- Result: the reported numbers can't tell a good reviewer from a copier, and a "planted defect → PASS" answer is scored as correct.

## Recommended improvements (priority order)

1. **Independent ground truth through mutation testing.** Take known-good models: the rsysdsl examples plus the 10 corpus models. Apply typed mutations: delete a connection, rename a type reference, drop a `satisfy`/`verify`, duplicate a part, orphan a requirement, add an unused def. The mutation type then gives the expected code. Measure (a) review recall per mutation type and (b) the review's false-positive rate on the unmutated models. Score LLMs against the mutations, not against review output.
2. Restrict `--ignore` to info/warning findings. Errors can't be ignored. List the suppressed findings in the dossier.
3. Fix the cross-view walkers:
   - `unperformed_action` should also count sub-actions, state `do`/entry/exit actions and refinements;
   - `unused_definition` should walk nested parts recursively, flow payloads and attribute types;
   - flows should count as connections.
4. Emit untyped ports as `port p;`. Never emit `: ` with an empty type.
5. Make unresolved references (including supertypes) an **error**.
6. Map review locations back to the user's source file and line, and set `package` from the real package.
7. Loop changes:
   - always use the `emitted_sysml` that `check` produced;
   - make a review failure non-fatal and log it;
   - log the residual findings;
   - fail closed if the markdown is empty;
   - pin the binary path;
   - gate only on errors and warnings until the info-level false-positive rate has been measured (step 1).
8. Fix the `expected_codes` names and actually score them. Add a regression test that every built-in example, apollo11 included, gets PASS with 0 warnings.
9. Extend `compare` to cover interface abstract/specializes and port items. Make Tier 2 compare fidelity too.
10. Put formatting-only changes in their own commits.

---

## Addendum: re-check against main 9ecbb49 (PRs #48, #49), 2026-12-07

Workspace tests: 258 passed, 0 failed. `review.rs`, `modeling_agent_loop.py` and `small_model_review_bench.py` are unchanged since ae284e4, so the review/benchmark findings above still stand. Each repro was re-run with old and new binaries:

| # | Status on 9ecbb49 |
|---|---|
| 1 `--ignore` hides errors | **Still open.** defect_orphan_req is FAIL, and with `--ignore orphan-requirement` it becomes PASS, rc 0 |
| 2 `unperformed_action` FPs | **Still open.** fp_subaction flagged; apollo11-model still NEEDS_FIXES with 4 FP `unperformed_action` |
| 3 `unused_definition` FPs | **Still open.** fp_nested_port and fp_flow_item still flagged |
| 4 `unconnected_port` ignores flows | **Fixed.** lint now counts owned `flows` as connections |
| 5 untyped port, unresolved `` | **Still open.** untyped_port still NEEDS_FIXES |
| 6 `--files` locations | **Still open.** `…sysml.sysml:10:18`, and package = file path |
| 7, 8 loop gate / loop bugs | **Still open** (file unchanged) |
| 9 seeded defects / circular benchmark | **Still open.** defect_unconnected_ports and defect_unperformed_action still PASS |
| 10 fidelity blind spots | **Partly addressed.** Tier 2 now prints a re-lifted fact *count* ratio (`facts=n/m`). Compare also now records top-level `satisfy`. It is a count, not a diff, so gains can mask losses. |
| 11 rustfmt noise | **Recurs.** audit.rs/lint.rs diffs are mostly reformatting again |

### New issues found in PRs #48/#49

- **N1 (Med): constructs that PR #49 lifts are silently dropped in the Rust DSL codegen.** PR #49 lifts `flow`, `bind`, nested `attribute def` and `enum def` into the IR. But the Rust DSL can't express them: the macros hard-code `flows`, `bindings`, `attribute_defs` and `enum_defs` to `vec![]`, and codegen never emits them. `rsysdsl lift` reports `unsupported_count: 0` anyway.
  - In the generated Rust, `flow of Fuel from tank.outp to engine.inp` (repros/fp_flow_item.sysml) and `bind x = y` (repros/bind_attr.sysml) disappear.
  - `attribute def Temp` and `enum def Mode` disappear as well (repros/nested_defs_comment.sysml). The attribute `t : Temp` is kept, so its type now points at a definition that is no longer there.
  - Tier 1 (`roundtrip-check`) works at IR level and keeps these constructs, so the loss only shows in the Rust path and Tier 2.
  - **Fix:** either report these constructs as `unsupported`/lossy in `lift` stats until the DSL can express them, or add DSL support.
- **N2 (Med): `compare` doesn't count flows, bindings, nested attribute/enum defs or comments as facts.** bind_attr.sysml gives 6 facts with or without `bind x = y`, and nested_defs_comment.sysml gives only 3 facts. Even Tier 1 can't detect losing them.
  - **Fix:** add them to `SemanticGraph`.
- **N3 (Low): satisfaction is matched by simple name in audit.** The new top-level `satisfy` handling marks requirements satisfied by *simple name* (`satisfied_req_names.insert(key)`). A same-named requirement in another package can hide a real `orphan-requirement`.

---

## Addendum 2: review of PR #50 (`fix/review-lift-codegen-bugs`, main 674e9f2)

Tests: 263 Rust passed, 0 failed; modeling_loop pytest 18 passed, 1 skipped.

### Verified fixed

- **#1 `--ignore` can hide errors.** Error findings can no longer be ignored: `--ignore orphan-requirement` still gives FAIL, rc 1. Suppressed warnings and infos are counted ("2 suppressed").
- **#2 `unperformed_action` false positives.** fp_subaction is clean. apollo11-model drops from 4 to 1 (`ExecuteLunarAscentBurn`, which is referenced only by `refines`; arguably a true info).
- **#3 `unused_definition` false positives.** fp_nested_port and fp_flow_item are clean.
- **#5 untyped port.** `untyped_port` now gets PASS; emit writes `port p;`.
- **#6 `--files` locations.** Locations are now the real file and line (`defect_unresolved_typo.sysml:8:29`). Multi-file review works.
- **N1 flow/bind.** These now get a visible `// [sysml-lift] unsupported in Rust DSL` comment. N2: compare now counts flows, bindings and nested defs.

### New regression: **Tier 2 on the corpus dropped from 7/10 to 5/10**

Same harness, same corpus (`fetch_sysml_corpus.py`), run on 9ecbb49 and on 674e9f2:

| model | 9ecbb49 | 674e9f2 |
|---|---|---|
| bike | T2 PASS (99/102 facts) | **FAIL(rustc)**: `cannot find type MassValue` |
| ev_sample | T2 PASS (34/52) | **FAIL(rustc)**: `cannot find type Input` |
| others | unchanged | unchanged |

**Cause:** `emit_rust_attribute_def` in codegen.rs emits every `attribute def` as a Rust **item** (`#[sysml::item]`, `DefCategory::Item`).

- `attribute def Mass :> ISQ::MassValue;` therefore becomes `#[sysml::specializes(MassValue)] pub struct Mass;`, and Rust can't resolve the stdlib type `MassValue`.
- Even when it compiles, the re-emitted SysML says `item def Temp`. Validation then fails with "AttributeUsage must be typed by DataType; the declared type is a ItemDefinition":

| repro | 9ecbb49 T2 | 674e9f2 T2 |
|---|---|---|
| nested_defs_comment.sysml | PASS (Temp silently dropped) | FAIL(validate): `item def Temp` |
| toplevel_attrdef.sysml (plain top-level `attribute def`) | def dropped | `#[sysml::item] struct Temp`, which re-emits as an item and is invalid |
| attrdef_collide.sysml (two parts each with a nested `attribute def Temp`) | PASS | FAIL(validate). Hoisting also **silently merges the two different `Temp` defs into one**. |
| attrdef_hoist_clash.sysml (package-level `Temp` plus nested `Temp`) | PASS | FAIL(validate), and the two are merged |

**Fix:**
- Emit attribute defs as attribute/value types, not items. That needs a `#[sysml::attribute_def]` (or similar) macro that keeps the `attribute def` keyword.
- Keep stdlib supertypes as string refs, as `attr(ty = "...")` already does.
- Don't hoist nested defs without a collision check. Either mangle the names (`A_Temp`) or report the construct as unsupported.

### Still open / new smaller issues

1. `lift` still reports `unsupported_count: 0` for flow and bind. Only the Rust source comment shows the loss, so the harness and the loop can't see it. Count them in `stats.unsupported_count` / `unsupported`.
2. Compare's new facts are IR-level (Tier 1), where nothing is lost. The Rust path (Tier 2) still uses only a fact **count**, so `facts=7/6`, `5/4` or `4/3` (gains) mask losses (e.g. bind_attr). Run the semantic diff on Tier 2's re-emitted file.
3. In the loop gate, error findings now block `finish` with **no cap**. A false or unfixable error (e.g. an audit FP) livelocks the loop until max turns. Cap it (e.g. 4 rounds), then finish with a logged "unresolved errors" status.
4. In the loop, `reviewed_code_hash` is only stored when there are no actionable findings. With leftover infos after 2 rounds, the review re-runs (cost only) on every `finish`.
5. Still open from before:
   - stale `target/{crate}.sysml` (emit only if missing);
   - `RuntimeError` on review/emit failure crashes the loop;
   - an empty `rev_md` lets findings through;
   - binary chosen by mtime;
   - the info codes `unperformed_action`, `unused_definition` and `unconnected_port` still gate;
   - the small-model benchmark is still circular (ground truth = review output). The seeded `defect_unconnected_ports` and `defect_unperformed_action` still give PASS.
6. An untyped port that is `connect`ed fails Tier 2 rustc (`(): PortConnectable` not satisfied). This was already the case before PR #50.
7. **Process:** the PR's CI runs unit and E2E tests but not the corpus round-trip harness, so the 7→5 regression shipped green. Pin the 10 corpus files (by sha256, already in manifest.json) into the repo, or cache them, and gate on Tier 2 ≥ baseline.

### Verdict on PR #50

Approve the review/loop/emit fixes. Request changes on the codegen attribute-def part (revert to "drop + report unsupported" or implement it properly) before relying on Tier 2 numbers.
