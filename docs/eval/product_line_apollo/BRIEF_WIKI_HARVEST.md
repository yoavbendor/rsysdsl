# Brief: BRIEF_WIKI.md with a harvest step (given to the model under test)

Follow `BRIEF_WIKI.md` exactly, with one more step after each verify round of its step 4 (and at least once after
the first model that passes `cargo test`). You may *run* this tool but not read its code:

    python3 <RSYSDSL>/tools/modeling_loop/harvest.py list <WORK>/apollo_line/apollo_line.sysml <WIKI> \
        --log <WORK>/outcomes.jsonl --top 30

It lists, for every passage your model cites, the values and names of that passage (and of its section) that are
not in the model yet, each with an id. **Decide every listed item:** model it (with a `/// Source:` line from the
line it is on), or decline it, and log each decision:

    python3 <RSYSDSL>/tools/modeling_loop/harvest.py decide --log <WORK>/outcomes.jsonl --id <ID> \
        --decision <modeled|other_element|out_of_scope|not_a_value|duplicate|not_found> --item "<item>" --note "<why>"

A logged item is not listed again. Stop harvesting when a list has nothing you would model (log the rest as
declined). Add to the report: how many items were listed, modeled and declined (by decision).
