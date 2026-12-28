# Brief: Apollo as a product line, from a wiki folder (given to the model under test)

Replace `<WORK>` with an empty directory outside both checkouts, `<RSYSDSL>` with the rsysdsl checkout, and
`<WIKI>` with the wiki folder (`docmem vault` of the English Wikipedia article "Apollo program" and the
articles it links to: one markdown page per article).

You are modeling the Apollo program as a product line with the `rsysdsl` Rust DSL. Your only source
of facts is the wiki folder `<WIKI>`; there is no other source text. Work alone.

Read only: the pages under `<WIKI>`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md` with its `topics/`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/PATTERNS.md` (Pattern 11),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/ERRORS.md`.
Do not read the code, tests, docs or examples of the checkout, and do not use the web.

The wiki: each page is one article; every section's text was checked against its source. `[[Page#Heading]]`
links to the file `Page.md` and that heading. Under many sections a line
`Related: [[Page#Heading|label]] (0.87) · ...` lists the most similar sections of *other* pages (by meaning).
Use your file tools (list, read with line numbers, grep). **Related pass (required):** after your first reads,
and again before you write the product line, open the `Related:` links of the sections you model from whose
labels name a part, a variant, a mission or a mission type you have not read yet, and model what they add.

1. Find out from the wiki which crewed Apollo flights there were, which mission types (letters) they
   belonged to, and which spacecraft and launch-vehicle hardware each type flew.
2. `<RSYSDSL>/target/release/rsysdsl new apollo_line --product-line --dir <WORK>/apollo_line`,
   then copy `<RSYSDSL>/Cargo.lock` into `<WORK>/apollo_line/`.
3. Model the product line: modules (and module variants), the product core, product features, and one
   product per mission type of the crewed flights, named `MissionC`, `MissionCPrime`, `MissionD`,
   `MissionF`, `MissionG`, `MissionH`, `MissionJ` (if the wiki gives other types, say so).
   Every attribute with a value gets a `/// Source: <page file> (line N): "quote"` line from a line you read;
   anything not found is a TBD with a reason.
4. Verify and fix (at most 12 rounds): `cargo test -q --offline` in the crate; emit with
   `cargo run -q --offline --bin emit-apollo-line -- -o apollo_line.sysml --omit-std`;
   `<RSYSDSL>/target/release/rsysdsl lint --files <abs>/apollo_line.sysml --strict --format markdown`;
   `<RSYSDSL>/target/release/rsysdsl product-matrix --files <abs>/apollo_line.sysml --format markdown`.
5. Log in `<WORK>/LOG.md`: every wiki read or search (what, whether it found what you needed, whether it came
   from a `Related:` link), and every fix round (command, first error verbatim, change, whether the docs said how).

Report: test/lint results, fix rounds, the product matrix, how many reads and searches (and how many came from
`Related:` links), which facts you could not find, decisions you were unsure about, and where rsysdsl's docs
or the wiki fell short.
