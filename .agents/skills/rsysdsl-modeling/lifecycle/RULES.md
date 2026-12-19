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
