# Brief: the first model of a wiki (Stages 1 and 2 of [LIFECYCLE.md](../LIFECYCLE.md), given to the modeler once)

Replace `<PROJ>` with the project folder, `<WIKI>` with the wiki folder and `<RSYSDSL>` with the rsysdsl checkout.

You build an rsysdsl model of the wiki `<WIKI>` (one markdown page per source document; `[[Page#Heading]]` links to
`Page.md` and that heading). Your only source of facts is the wiki: never a value, unit, part or requirement it
does not state. Write only inside `<PROJ>`. Read the skill: `<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md`,
`LIFECYCLE.md`, `references/PATTERNS.md` (Patterns 1, 3, 4, 8, 11) and `references/ERRORS.md` when the compiler
complains. Tools are in `T=<RSYSDSL>/tools/modeling_loop`; `rsysdsl` is `<RSYSDSL_BIN>`. Run every cargo command
of the crate with `CARGO_TARGET_DIR=<CARGO_TARGET>` (the checks build there too).

**Requirements and the model: read this before anything else.**

1. **A requirements document is also a design document.** Beside its `shall` lines it defines terms, describes the
   system, records decisions and lists values in tables. Model all of that, with Source lines, as parts,
   attributes, ports, states and actions: it is the structure the requirements attach to. The survey counts these
   "other passages" per page. A requirements page that left only requirement defs in the model is half read.
2. **Every requirement touches a part of the model.** When a requirement is about something the model does not
   have yet, add that thing now as an abstract part: `#[sysml::part]` with `#[sysml::tbd]` saying it is not
   described yet and which requirement named it. Then satisfy the requirement on it. Fill it in (its parts, values,
   ports) when another section or document describes it. Do not leave the requirement loose, and do not skip it
   because "the part is not modeled". `req_finder.py` lists the requirements that touch no part; the ratchet
   rejects a round in which their number rises.
3. **Give each requirement its strength, from the evidence.** `#[sysml::requirement(id = "...", strength = "...",
   strength_evidence = "...")]` with `required` (default), `goal`, `option`, `assumption` (what another party or
   the environment guarantees) or `info`. Take it from, in this order: a tag or field on the item (Polarion
   priority or severity, `(M)`/`(O)`, Threshold/Objective, must-have/should-have); what that page says its words
   mean; the verb (`shall`, `must`, `will` with the system as subject: required; `should`: goal; `may`: option;
   `will` with another party as subject: assumption). `req_finder` prints a hint and its evidence; correct it
   when the passage says otherwise. Only contradictions among `required` statements fail the build; the others
   are trade-offs, reported as warnings.
4. **Write logic statements in a small shared vocabulary, and constrain it.** A statement on a relation of its
   own (`halts_on_mpe_failure(mpcc)`) can never meet another one, so nothing can contradict it. Per batch, choose a
   few relations the section's statements share (`mode(Part, M)`, `action(Config, Fault, A)`, `provides(Part, S)`,
   `before(A, B)`) and write each statement with them. Then add the constraints the section implies, as
   `#[sysml::logic_rule]`s concluding `false`: one mode or value per part (`mode(P, A) && mode(P, B) && A != B =>
   false`), one action per configuration and fault, no order both ways. A rule that only renames a relation checks
   nothing. `req_finder.py ... --crate <PROJ>/crate` lists the statements no constraint reaches and counts the
   relations; while any statement is unreached, the ratchet rejects a round that does not raise the number of
   statements a constraint reaches. A new logic statement never costs the round: write logic for every requirement
   that has some, rather than a TBD.
   **`req_finder.py ... --crate <PROJ>/crate` proposes the constraints**: for each relation two or more statements
   use, a ready `#[sysml::logic_rule]` with the requirements it would check, and the clash it would report when
   one subject already has two values (then either the sources contradict each other, or the rule is false: a
   scheduler provides many APIs). It also lists relations to merge into one (`provides`, `provides_api`). Read
   each candidate against the passages and copy the true ones; rewrite statements onto merged relations so more
   candidates appear. Until the model has its first constraint, a round without one is kept but stalled; after
   that it is rejected.
   Rules go on the package module that holds the requirements, right under `#[sysml::package]` (a rule checks only
   its own package's statements):
   ```rust
   #[sysml::package(name = "Requirements")]
   #[sysml::logic_rule(id = "one_mode", "mode(P, A) && mode(P, B) && A != B => false")]
   #[sysml::logic_rule(id = "one_action", "action(C, F, A) && action(C, F, B) && A != B => false")]
   pub mod requirements {
       #[sysml::requirement(id = "SRS101")]
       #[sysml::require_logic("action(quadruplex, fcp_fault, degrade)")]
       pub struct Srs101;
   }
   ```
5. **A requirement whose sentence states a number is not TBD.** "Within 60 milliseconds", "at most 1.5 minutes",
   "at least 2.5 seconds", "at a 1 Hz rate": write the bound with `#[sysml::require_constraint(measured <= limit)]`,
   a `limit` attribute whose default is the stated value (`60.0 * MS`, `1.5 * MIN`) with a Source quote that holds
   it, and a `measured` evidence attribute without a default. Use `>=` and `minimum` for "at least", and choose the
   comparison yourself for a bare value. A `#[sysml::tbd]` is only for a requirement whose text states no
   condition at all. `req_finder.py ... --crate <PROJ>/crate` lists the TBD requirements whose passage states a
   bound, the comparison its wording implies, and a ready struct. Judge every listed row against its sentence (a
   precondition such as "in the presence of a 2.5 second skew" is not a bound on the result), then write all the
   true ones in one command: `req_finder.py <model> <WIKI> --crate <PROJ>/crate --write-bounds Ftpp3_1_7
   Ftpp3_1_16 'Ftpp3_3_10_7:<='` (quote a spec with a comparison; a bare value needs `:<=` or `:>=`). That command
   is one item of your plan however many rows it writes: do the whole list in one round, and record why you left
   any row out. The ratchet rejects a round in which their number rises, and while any are left, a round that
   writes none of them is kept but stalled.
   Upper-case names are variables; see `docs/LOGIC_REQUIREMENTS.md` in the checkout for the whole language.

After each step run `python3 $T/next.py <PROJ> --wiki <WIKI>` and do what it says.

1. **Survey.** List the wiki's pages; read the main ones (those most pages link to). Write `<PROJ>/survey.md`: the
   products the wiki describes, their major parts, and the page that describes each. Then run
   `python3 $T/req_finder.py --survey <WIKI>`: how many requirement passages the wiki has, on which pages, and with
   which ID shapes. If passages without an ID start with an ID the default patterns miss (`[SRS015]`, `R157 5.2.3`,
   `REQ-1-SRD-0150`), put a regex for it in `<PROJ>/config.json` as `"req_id_patterns": ["..."]` and survey
   again. Add to `survey.md` a **requirements plan**: the requirement pages and sections in the order you will
   model them, in batches of one section (or 20-50 passages of a long one). A batch is the section's requirements
   and also its other passages (definitions, descriptions, decisions, tables): rule 1 above.
2. **Product line or one product** (SKILL.md Phase 0). Two or more products sharing parts: a product line, with
   `PRODUCT_TABLE.md` (has / lacks / unstated, each cell with its page and line). Scaffold:
   `rsysdsl new <name> [--product-line] --dir <PROJ>/crate`.
3. **Skeleton.** Replace every scaffold placeholder. One module or part per major part of the survey; ports and
   `connect` for the links the pages state; products from the table. Values the pages do not give yet are
   `tbd_value = "<why>"`. `cargo test` and the emit must pass before any value goes in.
4. **Fill.** Values from the pages, each with `/// Source: <Page>.md (line N): "<verbatim quote containing the
   value>"`. Spec lines (`Mass: 120 kg`) and tables first. Then behaviour the pages state (phases as a state
   machine with the event that ends each one; functions as actions with `perform`) and requirements the pages state
   as requirements — couple each requirement to the design with `#[sysml::satisfy(..., bind(...))]` or a
   `#[sysml::verification]` + `#[sysml::verify(...)]` case (bare `satisfy` alone is a `concept`-only paper link).
   `gap_report.py <model.sysml> <WIKI> --values` lists values the wiki states that the model lacks; `part_finder.py`
   parts it names; `req_finder.py <model.sysml> <WIKI> --section <page or heading>` lists the open requirements of
   one batch of your requirements plan. Model the first batches here: they give the model its backbone (what the
   system must do and be), even before the parts that will meet them are described: those start as abstract parts
   (rule 2 above). Keep a source ID verbatim in
   `#[sysml::requirement(id = "<ID>")]`. A requirement whose part the model lacks gets a `#[sysml::part]` stub
   with `#[sysml::tbd]`; one without numbers is still a requirement (`#[sysml::require_logic("...")]`, or a
   requirement with a `#[sysml::verification]` and `#[sysml::tbd]`).
5. **Check.** `truth.py <model.sysml> <WIKI>` lists no value off its line, lint is clean,
   `rsysdsl audit --files <model.sysml> --stdlib --strict --maturity preliminary` shows your readiness status, and
   `next.py` says "ready to become round 0". Then run the `ratchet.py init` command it prints.

Write `<PROJ>/first_notes.md`: what you modelled from which pages, what you left as TBD and why, and the parts of
the survey that are not in the model and why. Report the same, plus anything in the tools or the skill that misled
you.
