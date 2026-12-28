# Brief: Apollo as a product line (given to the model under test)

Replace `<WORK>` with an empty directory outside the rsysdsl checkout and `<RSYSDSL>` with the checkout.

You are modeling the Apollo program as a product line with the `rsysdsl` Rust DSL. Work alone.

Read only: `<WORK>/SOURCE.md` (copy of this folder's SOURCE.md),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md` with its `topics/`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/PATTERNS.md` (Pattern 11),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/ERRORS.md`.
Do not read `examples/`, `crates/`, `tests/`, `docs/` or `tools/` of the checkout.

1. `cd <RSYSDSL> && cargo run -q -p sysml-cli -- new apollo_line --product-line --dir <WORK>/apollo_line`,
   then copy `<RSYSDSL>/Cargo.lock` into `<WORK>/apollo_line/`.
2. Replace the placeholders with the Apollo product line from SOURCE.md: modules (and module
   variants), the product core, product features, and one product per mission type, named
   `MissionC`, `MissionCPrime`, `MissionD`, `MissionF`, `MissionG`, `MissionH`, `MissionJ`.
   Only values stated in SOURCE.md; anything else is a TBD with a reason.
3. Verify and fix (at most 12 rounds): `cargo test -q --offline` in the crate; emit with
   `cargo run -q --offline --bin emit-apollo-line -- -o apollo_line.sysml --omit-std`;
   `rsysdsl lint --files <abs>/apollo_line.sysml --strict --format markdown`;
   `rsysdsl product-matrix --files <abs>/apollo_line.sysml --format markdown`.
4. Log every fix round in `<WORK>/LOG.md`: command, first error (verbatim), change, and whether
   the docs said how to fix it (doc/section, or "not in docs").

Report: test/lint results, fix rounds, the product matrix, decisions you were unsure about, and
where the docs were unclear, missing or wrong.
