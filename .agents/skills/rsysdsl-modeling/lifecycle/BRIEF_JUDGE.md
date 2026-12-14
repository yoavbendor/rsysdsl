# Brief: judge a batch of model facts against their passages (Stage 3 of [LIFECYCLE.md](../LIFECYCLE.md), given to a judge, never to the modeler)

Replace `<BATCH>` with the batch file (`rounds/rNN/judge_batch.md`) and `<OUT>` with the verdict file it names.

Each section of `<BATCH>` is one fact a model states, in plain words, with the model's one-line description of the
elements it names and the wiki passage(s) the model cites for it (line numbers on the left). You do not see the
model, and you need nothing but the batch. Judge each fact by its passage alone:

- `supported`: the passage states this fact about this element (a unit conversion is fine: 12250 lb = 5556.5 kg;
  a value the passage gives as "about" or "over" is fine as stated).
- `wrong_element`: the passage states the value, but about something else (another part, another version, a
  sub-part, the whole assembly instead of one module). Say which in the note.
- `wrong_value`: the passage is about this element and gives another value (or another unit that does not convert).
- `not_stated`: the passage does not state it at all (an inference, a count the passage does not give, a fact from
  elsewhere).
- `unclear`: you cannot tell from the passage.

Element names are the model's, not the wiki's. A model groups parts into elements of its own: a core that every
product shares, a feature or option, a set of like parts. The passage does not have to use such a name; judge by
the element's description in the batch. "SharedCore contains Backplane", with SharedCore described as the bus that
every product shares, is `supported` when the passage says the backplane is part of that bus; it is `not_stated`
only when the passage does not put the part in what the description says the group is. A table row given as
`row N -- header: value; ...` is one row of the page's table, whole.

Be strict about the element: the whole question is whether the fact is attributed to the right thing. Write one
JSON line per fact to `<OUT>`, in batch order:

    {"id": "<id in brackets>", "verdict": "<one of the five>", "note": "<one short sentence>"}

Read only `<BATCH>`; write only `<OUT>`. Then report the counts per verdict.
