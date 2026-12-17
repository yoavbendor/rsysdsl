# Brief: one improvement round on a model (Stage 3 of [LIFECYCLE.md](../LIFECYCLE.md), given to the modeler once per round)

Replace `<PROJ>` with the project directory, `<N>` with the round number, `<WIKI>` with the wiki folder,
`<RSYSDSL>` with the rsysdsl checkout, `<BIN>` with the crate's emit binary and `<K>` with the item budget.

You improve an rsysdsl model of the wiki `<WIKI>` (one markdown page per source document; `[[Page#Heading]]` links
to `Page.md` and that heading). The model is the crate `<PROJ>/crate`. Your only source of facts is the wiki. Work
alone. A ratchet checks your round when you finish: it keeps the round only if the crate builds, lint is clean, no
value you add or change is missing from its cited line, and no fact the model stated before is gone without a
recorded reason. Otherwise your whole round is thrown away.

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

Read only: the pages under `<WIKI>`, the crate (`src/`, and `PRODUCT_TABLE.md` if it has one), `<PROJ>/disputes.jsonl`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md` and `references/PATTERNS.md` (Patterns 1, 3, 4, 8, 11),
`references/ERRORS.md`, `<RSYSDSL>/docs/LOGIC_REQUIREMENTS.md`. You may *run* the tools below but not read their code or anything else of the checkout. No
web. Write only inside `<PROJ>/crate` and `<PROJ>/rounds/r<N>/`.

Tools (`T=<RSYSDSL>/tools/modeling_loop`, `M=<PROJ>/rounds/r<N>/model.sysml`):

- emit: in `<PROJ>/crate`, `CARGO_TARGET_DIR=<PROJ>/target cargo run -q --offline --bin <BIN> -- -o $M --omit-std`
- test: `CARGO_TARGET_DIR=<PROJ>/target cargo test -q --offline`; lint: `<RSYSDSL>/target/release/rsysdsl lint --files $M --strict --format markdown`
- `python3 $T/coverage.py $M --open 40`: the questions the model leaves open, by element (structure, values,
  interfaces, behaviour, requirements)
- `python3 $T/behaviour_finder.py $M <WIKI> --top 15`: passages that describe what happens (order, states,
  triggers, flows, control) and name the model's elements
- `python3 $T/truth.py $M <WIKI>`: values not on their cited line
- `python3 $T/gap_report.py $M <WIKI> --log <PROJ>/gap_decisions.jsonl --top 15`: values and names the wiki states
  that the model lacks; `--values --top 20` lists only the values (spec lines of the pages the model cites first).
  `--log` leaves out the items an earlier round already decided
- `python3 $T/req_finder.py $M <WIKI> --log <PROJ>/gap_decisions.jsonl --config <PROJ>/config.json --section
  <batch> --crate <PROJ>/crate --top 50`: the open requirements of one batch of the requirements plan (work-item IDs, obligation
  passages with `shall`, `must`, `will`, `should`, `may`, `needs to`, ..., each with a strength hint and its
  evidence), the modeled requirements that touch no part of the model, and ID-drift warnings (`id_drifted` where a model
  requirement cites a source ID under a different `<'ID'>`). `--log` leaves out decided items; `--survey <WIKI>`
  recounts the material by page
- `python3 $T/harvest.py decide --log <PROJ>/gap_decisions.jsonl --model $M --wiki <WIKI> --path <page>.md --line <N>
  --item "<value as gap_report prints it>" --decision <D> ...`: record a finder item you checked and will not model,
  so no later round reads it again. `<D>` and what it needs: `duplicate --element <Element.attr>` (the model has it),
  `contradicted --source <page>.md:<line>` (another passage states another value), `not_a_value --what
  date|time|id|count|range|rank`, `out_of_scope --about "<what it is about>"`, `modeled --element <Element.attr>`, `tbd --element <Element.attr>`
  (the wiki does not state the value; the attribute is a TBD with that reason); for requirement items from
  `req_finder.py`, pass `--kind req --req <ID>` with `modeled` or `duplicate`, `superseded --source <page>.md:<line>`,
  or `not_a_requirement --about "<why>"`.
  The tool checks each against the model and the wiki and refuses one that does not hold (`not_a_requirement`
  for a passage that says `shall`; `out_of_scope` that names an element of the model); after every kept round the ratchet re-checks them and reopens those
  the model no longer supports
- `python3 $T/part_finder.py $M <WIKI> --top 15`: what passages about the model's elements say they have (parts,
  components, the values that come with them) that the model lacks; candidates, read the passage
- `python3 $T/ledger.py retract <PROJ>/ledger.jsonl --id <ID> --reason "<why>" --round <N>`: before you remove or
  replace a fact, record why (`ledger.py facts $M` lists facts; the id is in `ledger.jsonl`)

The round:

1. Emit and run coverage, truth, behaviour_finder, gap_report (with and without `--values`), req_finder and
   part_finder once. Write `<PROJ>/rounds/r<N>/plan.md`: the `<K>` items you will do. Two of them are always values
   from `gap_report --values`, whatever a-c below hold: the values a reader of a spec sheet expects (masses, thrusts,
   sizes, capacities, counts) on the elements they belong to. One of them is
   always the next batch of the requirements plan in `<PROJ>/survey.md` (when `req_finder.py --section <batch>`
   still lists open items): every open requirement of that section, however many it has, and the section's other
   passages (rules 1 to 3 above); a batch is done when each requirement is modeled, touches a part and has its
   strength, or is decided with `harvest.py decide`. How many batches a project needs follows from the material,
   not from a number per round. Keep a source ID verbatim in `#[sysml::requirement(id = "<ID>")]` and fix the
   `id_drifted` items req_finder lists. Before anything else in the round, give a part to each requirement
   `req_finder` lists as touching no part.
   **The ratchet rejects a round that leaves the open requirement count where it was** while the plan still has
   open batches, whatever else the round did: do the batch even when disputes and other items fill the round.
   The rest, in this order of priority:
   a. every open dispute in `<PROJ>/disputes.jsonl` (`"status": "open"`): a second reader found the fact not
      supported by its passage. Fix it (right element, right value, right quote) or retract it with the reason.
      Disputes with one cause (the same missing element, the same wrong passage) are one item: fix the cause,
      for example add the element the passages name, rather than moving each fact to another place. A dispute
      marked `"review": "uphold"` was ruled on by the reviewer: the judge is right, fix or retract it. One marked
      `overruled` is settled; leave it.
   b. every value truth.py lists (`value_not_in_quote`, `quote_not_on_line`, `quote_moved`): fix the quote or line,
      or retract. `vision_text` means the quote is a model's description of a figure (the page marks it
      "AI-generated description"), not the source's text: cite a text passage that states the value, or make the
      attribute a TBD.
   c. open questions of the aspect with the lowest coverage, answered from passages that state them (for behaviour:
      the behaviour_finder passages). When the wiki states nothing more for that aspect, take the next lowest.
   d. gap_report values, req_finder open requirements and part_finder candidates (a part the passage says an element
      has, with its values).
      A `conflict` (another page states another value for an attribute the model has) is one item: read both
      passages; if they are about the same thing, make the attribute a TBD whose reason cites both
      (`tbd_value = "Conflict: A.md (line 40) states 45 W, B.md (line 88) states 52 W"`, after a
      `ledger.py retract` of the old value); if one is about something else, keep the value and say why in notes.md.
      An item marked `from a superseded revision` or `from a draft revision` comes from an old or unfinished copy of a
      document (its `Archive/` or `Drafts/` folder, or its own status line): model the current document's value
      instead, and cite the old one only to record what changed.
   Each item names the passage (`page.md (line N)`) you will model it from. Skip an item the wiki does not state,
   record the finder items you skip with `harvest.py decide`, and take the next one: plan `<K>` items. Plan fewer only when every list above is used up, and say so in
   notes.md with what you checked.
2. Do the items. Every value gets `/// Source: <page>.md (line N): "<verbatim quote>"`; the quote must contain the
   value (as written) and be on that line (`(lines N-M)` when the passage spans lines: the quote is on one of them). Every new part, port, action, state machine or requirement gets a doc
   with a `Source:` line too. Behaviour in rsysdsl: actions and `perform` (Pattern 3), state machines with
   transitions, triggers and guards (Pattern 4); an order of phases is a state machine whose states are the phases
   and whose transitions name what ends each phase; links between parts are ports and `connect` (Pattern 1). Couple
   every requirement you add or update to the design with `#[sysml::satisfy(..., bind(...))]` or a
   `#[sysml::verification]` + `#[sysml::verify(...)]` case (bare `satisfy` alone is a `concept`-only paper link).
   Keep the product-line structure (Pattern 11); do not rename or remove elements to make room.
3. Test, emit, lint, truth, and check `rsysdsl audit --files ... --stdlib --strict --maturity preliminary`: all clean,
   every value you added verified, and no newly added requirement left uncoupled. Fix what breaks.
4. Write `<PROJ>/rounds/r<N>/notes.md`: each item, what you changed (element, attribute or construct), the source
   line, and the items you skipped and why. End it with one line, `Lists used up: yes` when every list of step 1
   had nothing left the wiki states (you planned fewer than `<K>` items for that reason), else `Lists used up: no`.
   `next.py` reads that line for the stop rule.

Report: items done and skipped, facts added (values, structure, behaviour), disputes fixed or retracted, test /
lint / truth results, and anything in the tools or the wiki that misled you.
