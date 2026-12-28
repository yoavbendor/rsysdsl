# Brief: one model-led round (an alternative to BRIEF_ROUND.md: the modeler, not the finders, picks what to add)

Replace `<PROJ>` with the project directory, `<N>` with the round number, `<WIKI>` with the wiki folder,
`<RSYSDSL>` with the rsysdsl checkout, `<BIN>` with the crate's emit binary and `<K>` with the item budget.
The FOCUS line below stands for the text of [BEHAVIOUR.md](BEHAVIOUR.md) until one round is kept, then, when the model
is to be simulated, for that of [RUN.md](RUN.md) until one more is, then for nothing.

You improve an rsysdsl model of the wiki `<WIKI>` (one markdown page per source document; `[[Page#Heading]]` links
to `Page.md` and that heading). The model is the crate `<PROJ>/crate`. Your only source of facts is the wiki. Work
alone. A ratchet checks your round when you finish: it keeps the round only if the crate builds, lint is clean, no
value you add or change is missing from its cited line, and no fact the model stated before is gone without a
recorded reason. Otherwise your whole round is thrown away.

This round has no finder lists. You decide what the model lacks, by reading the model and the wiki. There is no
"done": the loop runs another round after yours whatever you find, so never stop because the model looks complete.
Find the next thing.

<RULES>

<FOCUS>

Read only: the pages under `<WIKI>`, the crate (`src/`, and `PRODUCT_TABLE.md` if it has one), `<PROJ>/disputes.jsonl`,
earlier rounds' `<PROJ>/rounds/*/notes.md`, `<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md` with the
`topics/` pages it lists, `references/PATTERNS.md` (Patterns 1, 3, 4, 8, 11), `references/ERRORS.md`. You may *run* the tools below but not
read their code or anything else of the checkout. No web. Write only inside `<PROJ>/crate` and `<PROJ>/rounds/r<N>/`.
An earlier round's "tool gap", "cannot model", "not modeled, as in rN" or "the same open items" describes the skill
and the model as they were then, and both change between rounds: before you repeat one, look it up in the
`topics/` pages and PATTERNS.md. If they now cover it, model it; if not, say which section you checked. An item you skip for a
reason that will not change gets a `harvest.py decide`, so it leaves the list: do not carry it from round to round.

Tools (`T=<RSYSDSL>/tools/modeling_loop`, `M=<PROJ>/rounds/r<N>/model.sysml`):

- emit: in `<PROJ>/crate`, `CARGO_TARGET_DIR=<CARGO_TARGET> cargo run -q --offline --bin <BIN> -- -o $M --omit-std`
- test: `CARGO_TARGET_DIR=<CARGO_TARGET> cargo test -q --offline`; lint: `<RSYSDSL_BIN> lint --files $M --strict --format markdown`
- `python3 $T/coverage.py $M --open 60`: per element, the questions the model leaves open (what it is made of, its
  values, ports, connections, what flows, what it does, its states, the requirements it meets)
- `<RSYSDSL_BIN> review --files $M --stdlib --format markdown`: the model atlas and its findings (unused
  definitions, wide parts, units)
- `python3 $T/truth.py $M <WIKI>`: values not on their cited line
- `python3 $T/harvest.py decide --log <PROJ>/gap_decisions.jsonl --model $M --wiki <WIKI> --path <page>.md --line <L>
  --item "<what you looked for>" --decision tbd --element <Element, Element.attr or StateMachine.state>`: record that the wiki leaves
  something open, after you made it a TBD with that reason
- the same with `--kind req --decision not_a_requirement --about "<why>"`: an open requirement item that obliges no
  one (a plan, a prediction, a story: "will be deployed in spring", "students will build"); refused if it says `shall`
- `python3 $T/ledger.py retract <PROJ>/ledger.jsonl --id <ID> --reason "<why>" --round <N>`: before you remove or
  replace a fact, record why (`ledger.py facts $M` lists facts; the id is in `ledger.jsonl`)
- `python3 $T/ratchet.py round <PROJ> <N> --dry`: what the ratchet will decide, without deciding

The round: `<K>` items, alternating the two moves below (model-led, doc-led, model-led, ...).

1. Emit, then run coverage and review. Read the notes of the last two rounds, so you do not repeat their items.
2. **Model-led item.** Pick one thing in the model that is missing, not understood or left hanging:
   - a part whose function, states or connections are unknown; a port nobody connects; an item or signal that is
     produced and consumed by nothing (an output nobody uses, an input with no source);
   - an action without a performer, inputs or outputs; a state with no way out or no trigger;
   - a part named but empty; a TBD; a value that would need another value to make sense (a capacity without its
     voltage, a rate without its period);
   - an open dispute in `<PROJ>/disputes.jsonl` (`"status": "open"`): fix or retract it, with the reason.
   Search the wiki for what reconciles it (Grep the pages for the element's names and synonyms; read the
   surrounding section). Model what the passage states. If the wiki states nothing, make it a TBD with that reason
   and record it with `harvest.py decide`, so later rounds do not look again.
3. **Doc-led item.** Pick a page and section the model cites little or not at all, read it, and pick one thing it
   states that the model does not have: a part, a value, a connection, a flow, a behaviour (an order of events,
   a mode, a trigger, a fault and its handling), a requirement, a difference between products. Model it on the
   element it belongs to.
4. Every value gets `/// Source: <page>.md (line N): "<verbatim quote>"`; the quote contains the value as written
   and is on that line. Every new part, port, action, state machine or requirement gets a doc with a `Source:` line.
   Behaviour: actions and `perform` (Pattern 3), state machines with transitions, triggers and guards (Pattern 4);
   links between parts are ports and `connect` (Pattern 1). Keep the product-line structure (Pattern 11); do not
   rename or remove elements to make room.
5. Run `ratchet.py round <PROJ> <N> --dry`: fix every line under `"reasons"` and run it again until there are none.
6. Write `<PROJ>/rounds/r<N>/notes.md`: each item, which move found it (model-led or doc-led), what was missing,
   the passage that settled it (`page.md (line N)`) and what you changed; and the items you looked for and did not
   find. End with one line: `Next: <the most promising thing you saw and did not do>`.

Report: items done (model-led and doc-led), facts added, disputes fixed or retracted, the ratchet's dry-run result,
and anything in the tools or the wiki that misled you.
