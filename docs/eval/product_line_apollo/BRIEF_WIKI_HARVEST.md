# Brief: BRIEF_WIKI.md with a harvest step (given to the model under test)

Follow `BRIEF_WIKI.md` exactly, with one more step after each verify round of its step 4 (and at least once after
the first model that passes `cargo test`). You may *run* this tool but not read its code:

    python3 <RSYSDSL>/tools/modeling_loop/harvest.py list <WORK>/apollo_line/apollo_line.sysml <WIKI> \
        --log <WORK>/outcomes.jsonl --top 30

It lists, for every passage your model cites, the values of that passage (and of its section) that are not in the
model yet, each with an id. A table is not split into cells: it gives one `column` item per column worth a decision,
with the values per model element (`distinguishing`: sets your products apart; `constant`: the same on all of them;
columns that change from row to row of one product, such as dates and crews, are left out).

**Decide every listed item:** model it (with a `/// Source:` line from the line it is on), or decline it. Each
decision is logged with a reason the tool checks against your model and the wiki; it refuses a reason that does not
hold, and then the item is still yours to decide:

    D="python3 <RSYSDSL>/tools/modeling_loop/harvest.py decide --log <WORK>/outcomes.jsonl \
        --model <WORK>/apollo_line/apollo_line.sysml --id <ID> --item '<item as listed>'"
    $D --decision modeled      --element <Element>.<attribute>   # the attribute that now holds it
    $D --decision duplicate    --element <Element>.<attribute>   # the same fact is there, written otherwise
    $D --decision contradicted --wiki <WIKI> --source '<page>.md:<line>'   # a line stating another value, same unit
    $D --decision not_a_value  --what <date|time|id|count|range|rank>
    $D --decision out_of_scope --about '<what the value is about>'   # refused when that is something you model

`--element` takes the names of the emitted `apollo_line.sysml` (`SaturnV.lunarPayload`), not the wiki's. Run `cargo run`/`cargo test` before `--decision modeled`, so the emitted model the tool checks holds your new
attribute. A logged item is not listed again. Stop harvesting when a list is empty or every listed item is decided.
Add to the report: how many items were listed, modeled, and declined by decision, and every refused decision with
what you did instead.
