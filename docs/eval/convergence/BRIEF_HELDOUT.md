# Brief: a held-out fact set for scoring models of a wiki (given to a fact writer, never to a modeler)

Replace `<WIKI>` with the wiki folder, `<OUT>` with the output file, `<SUBJECT>` with one paragraph on what the
models of this wiki are meant to cover, and `<N>` with the number of facts per kind.

You write the answer key that models built from `<WIKI>` will be scored against. You never see a model. Your
facts must be ones a good model of the subject below would contain, stated in the wiki, and checkable.

Subject: <SUBJECT>

Read only the pages under `<WIKI>` (one markdown page per source document; `[[Page#Heading]]` links to `Page.md`
and that heading). Use file tools (list, grep, read with line numbers). Do not read anything else, do not use the
web, and do not write anywhere but `<OUT>`.

Write `<OUT>` as JSON lines, one fact per line:

    {"id": "v01", "kind": "value", "statement": "<one sentence>", "subject": ["<name>", "<alias>", ...],
     "attribute": ["<word>", ...], "value": 12.5, "unit": "kg", "approx": false,
     "source": "<page>.md:<line>", "quote": "<verbatim text from that line>"}

Kinds, `<N>` facts each, spread over the whole subject (not ten from one table):

- `value`: a number with a unit (or none for a count) that belongs to one element of the subject: a mass, a
  power, a dimension, a capacity, a duration, a count of parts. `subject` lists the names the wiki uses for the
  element (full name, short name, acronym); `attribute` the words that say which value it is ("mass", "dry").
  `approx` true when the wiki says about, over, nearly. Keep the unit the wiki uses.
- `structure`: one element has, or lacks, a part or an option; or one product has a part another lacks; or one
  thing is a version of another. Write `"relation": "has" | "lacks" | "variant_of"`, `"object": [names]`.
- `behaviour`: something that happens: an order of steps ("after X, Y"), a mode or state and what moves the
  subject into or out of it, a condition that triggers an action, a flow or signal from one part to another, a
  feedback or control loop. Write `"relation": "precedes" | "state" | "transition" | "triggers" | "flows_to" |
  "controls"`, and `"object": [names]`. A `state` fact names the state; a `transition` fact the from and to
  states and, in `"trigger"`, what causes it.

Rules:
- The `quote` must be copied character for character from the cited line, and the line must state the fact on its
  own or with its section heading. No inference across pages; no facts from your own knowledge.
- Only facts about the subject as described, at the level of its products, their parts and their operation. Skip
  biography, history, politics, cost, dates of events, people's names, and per-unit serial numbers.
- Prefer facts the wiki states once and plainly. If two pages disagree, skip the fact and note both lines in
  `<OUT>.conflicts.md`.
- Ids: `v01..`, `s01..`, `b01..`.

When done, check every line of `<OUT>` parses as JSON and every quote is on its line, and report: counts by kind,
the pages you used (how many facts from each), and the conflicts you skipped.
