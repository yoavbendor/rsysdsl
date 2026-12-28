# Brief: Apollo as a product line, from a docmem knowledge base (given to the model under test)

Replace `<WORK>` with an empty directory outside both checkouts, `<RSYSDSL>` and `<DOCMEM>` with the
checkouts, and `<KB>` with the docmem database (the English Wikipedia article "Apollo program" and the
articles it links to).

You are modeling the Apollo program as a product line with the `rsysdsl` Rust DSL. Your only source
of facts is the docmem knowledge base; there is no other source text. Work alone.

Read only: `<DOCMEM>/MINI_SKILL.md` (how to search the knowledge base),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md` with its `topics/`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/PATTERNS.md` (Pattern 11),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/ERRORS.md`.
Do not read the code, tests or examples of either checkout, and do not use the web.

docmem: `<DOCMEM>/.venv/bin/docmem find --db <KB> "..."`, `read`, `trace`, `outline`, `note`
(no chat model is configured: use the commands that need none).

1. Find out from the knowledge base which crewed Apollo flights there were, which mission types
   (letters) they belonged to, and which spacecraft and launch-vehicle hardware each type flew.
2. `cd <RSYSDSL> && cargo run -q -p sysml-cli -- new apollo_line --product-line --dir <WORK>/apollo_line`,
   then copy `<RSYSDSL>/Cargo.lock` into `<WORK>/apollo_line/`.
3. Model the product line: modules (and module variants), the product core, product features, and one
   product per mission type of the crewed flights, named `MissionC`, `MissionCPrime`, `MissionD`,
   `MissionF`, `MissionG`, `MissionH`, `MissionJ` (if the knowledge base gives other types, say so).
   Every attribute with a value gets a `/// Source: <article title> § <section>: "quote"` line from a
   passage you `read` with `[status: ok]`; anything not found is a TBD with a reason.
4. Verify and fix (at most 12 rounds): `cargo test -q --offline` in the crate; emit with
   `cargo run -q --offline --bin emit-apollo-line -- -o apollo_line.sysml --omit-std`;
   `rsysdsl lint --files <abs>/apollo_line.sysml --strict --format markdown`;
   `rsysdsl product-matrix --files <abs>/apollo_line.sysml --format markdown`.
5. Log in `<WORK>/LOG.md`: every docmem query (command, whether it found what you needed), and every
   fix round (command, first error verbatim, change, whether the docs said how).

Report: test/lint results, fix rounds, the product matrix, how many docmem queries, which facts you
could not find, decisions you were unsure about, and where rsysdsl's docs or docmem fell short.
