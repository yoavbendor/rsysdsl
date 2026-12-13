# Brief: one gap-filling round on an existing model (given to the model under test)

Replace `<CRATE>` with the model crate, `<BIN>` with its emit binary, `<WIKI>` with the wiki folder, `<SEEN>` with
the transcript of the run that built the model, `<WORK>` with an empty directory for your files, `<RSYSDSL>` with
the rsysdsl checkout, and `<ARM>` with `harvest` or `plain`.

You are improving an rsysdsl model that is incomplete. Your only source of facts is the wiki folder `<WIKI>`
(one markdown page per source document; `[[Page#Heading]]` links to `Page.md` and that heading). Work alone.

Read only: the pages under `<WIKI>`, the crate's `src/`, `<RSYSDSL>/.agents/skills/rsysdsl-modeling/MINI_SKILL.md`,
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/PATTERNS.md` (Pattern 11),
`<RSYSDSL>/.agents/skills/rsysdsl-modeling/references/ERRORS.md`. You may *run* the two tools named below but not
read their code, nor anything else of the checkout, and do not use the web.

Commands (`T=<RSYSDSL>/tools/modeling_loop`, `M=<WORK>/model.sysml`):

- emit: in `<CRATE>`, `cargo run -q --offline --bin <BIN> -- -o <WORK>/model.sysml --omit-std`
- gaps: `python3 $T/gap_report.py $M <WIKI> --seen <SEEN> --log <WORK>/outcomes.jsonl --top 15`
- after a fill (arm `harvest` only): `python3 $T/gap_report.py $M <WIKI> --seen <SEEN> --log <WORK>/outcomes.jsonl
  --since <WORK>/model_prev.sysml --top 15` (the `from the fill:` lines first)
- decide an item (arm `harvest` only): `python3 $T/harvest.py decide --log <WORK>/outcomes.jsonl --id <ID>
  --decision <modeled|other_element|out_of_scope|not_a_value|duplicate|not_found> --item "<item>" --note "<why>"`

Each gap line names a kind, what is missing, and a passage (`page.md (line N)`) to read. Kinds: `read_unused`
(values in a passage the model's author saw that are not in the model), `table_value`, `product_contrast` (a name
that sets one product apart), `unread_related`, `unmodeled_term`, `open_tbd` (an open TBD), `sibling` (a value
most siblings have).

1. Emit, then `cp <WORK>/model.sysml <WORK>/model_0.sysml` and `cp <WORK>/model.sysml <WORK>/model_prev.sysml`.
   Run `cargo test -q --offline` once to see it passes.
2. Run *gaps*. **Work through the first 8 gaps of this first list, in its order** (one at a time; each counts,
   whether you fill it or decline it; the list's order changes as you work, so keep to the first one):
   - read the passage (and its section) in the wiki;
   - if the model should have it: add or change the attribute, part, variant or feature, every value with a
     `/// Source: <page file> (line N): "verbatim quote"` from a line you read; an open TBD it resolves goes;
   - if not (not stated, out of the model's scope, a date or a count of nothing modeled, already there under
     another name): leave the model and note why;
   - `cargo test -q --offline`, emit; fix what breaks.
   **Arm `harvest`, after each filled gap:** run *after a fill*. For every `from the fill:` line (items of the
   passages you just cited, and of their sections): model it with a source, or decide it, and log each one with
   *decide* (`modeled` for what you modeled; the id is in brackets). These items do not count toward the 8. Then
   `cp <WORK>/model.sysml <WORK>/model_prev.sysml` and go on with the next gap of the first list.
   **Arm `plain`:** no harvest step; just go on with the next gap.
3. At the end: `cargo test -q --offline`, emit,
   `<RSYSDSL>/target/release/rsysdsl lint --files <WORK>/model.sysml --strict --format markdown` (clean, or say
   why not), and check every `Source:` quote you added is verbatim on the cited line.
4. Log in `<WORK>/LOG.md`: each gap (kind, what, outcome: filled / not stated / out of scope / already there, the
   attributes you added), and in arm `harvest` each harvested item and its decision.

Report: gaps filled and how, attributes added (count, and how many came from harvested items), items declined
and why, test/lint results, anything in the gap list or the tools that misled you.
