# Brief: the first model of a wiki (Stages 1 and 2 of [LIFECYCLE.md](../LIFECYCLE.md), given to the modeler once)

Replace `<PROJ>` with the project folder, `<WIKI>` with the wiki folder and `<RSYSDSL>` with the rsysdsl checkout.

You build an rsysdsl model of the wiki `<WIKI>` (one markdown page per source document; `[[Page#Heading]]` links to
`Page.md` and that heading). Your only source of facts is the wiki: never a value, unit, part or requirement it
does not state. Write only inside `<PROJ>`. Read the skill: `<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md`,
`LIFECYCLE.md`, `references/PATTERNS.md` (Patterns 1, 3, 4, 8, 11) and `references/ERRORS.md` when the compiler
complains. Tools are in `T=<RSYSDSL>/tools/modeling_loop`; `rsysdsl` is `<RSYSDSL>/target/release/rsysdsl`.

After each step run `python3 $T/next.py <PROJ> --wiki <WIKI>` and do what it says.

1. **Survey.** List the wiki's pages; read the main ones (those most pages link to). Write `<PROJ>/survey.md`: the
   products the wiki describes, their major parts, and the page that describes each.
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
   parts it names; `req_finder.py <model.sysml> <WIKI>` lists unmodeled work-item/Polarion IDs and obligation
   passages. Always preserve original work-item/Polarion IDs verbatim in `#[sysml::requirement(id = "<ID>")]`, and
   never skip qualitative obligations (`#[sysml::require_logic("...")]`) or requirements whose component is missing
   yet (add a `#[sysml::part]` stub with `#[sysml::tbd]` or satisfy on the owning system with `#[sysml::tbd]`).
5. **Check.** `truth.py <model.sysml> <WIKI>` lists no value off its line, lint is clean,
   `rsysdsl audit --files <model.sysml> --stdlib --strict --maturity preliminary` shows your readiness status, and
   `next.py` says "ready to become round 0". Then run the `ratchet.py init` command it prints.

Write `<PROJ>/first_notes.md`: what you modelled from which pages, what you left as TBD and why, and the parts of
the survey that are not in the model and why. Report the same, plus anything in the tools or the skill that misled
you.
