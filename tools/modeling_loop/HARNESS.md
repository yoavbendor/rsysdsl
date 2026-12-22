# The modeling loop's harness: how it works, and how to merge your own

For a person or a coding agent that has a harness of its own (for example for a local OpenAI-compatible server) and wants to bring it
together with this one. The code is `modeling_agent_loop.py`, and its comments say why each part is there. docmem has the same kind of guide for its
question-answering agent: `docs/HARNESS.md` in the docmem repository.

## Which route for which model

| Model | Options |
|---|---|
| **Claude Haiku 5.5 or any other Claude** | **`--provider anthropic --model claude-haiku-5-5`**, with `ANTHROPIC_API_KEY` |
| Any other model behind an OpenAI-compatible server | `--provider openai --api-base http://127.0.0.1:8001/v1 --model <name>` |

**The trap:** `--provider` is `openai` unless you say otherwise, so `--model claude-haiku-5-5` alone goes to the wrong route. The loop prints a
warning then. (`model_from_docs.py` has `anthropic` as its default.)

A company gateway is fine for Claude when it speaks the Anthropic Messages API (`/v1/messages`): set `ANTHROPIC_BASE_URL` or `--api-base`, without the
`/v1/messages`. `DOCMEM_AUTH=token-cmd` works on the OpenAI route only; the Anthropic route sends its key as `x-api-key`.

## Why the Anthropic API for Haiku

- **It keeps its reasoning.** Haiku 5.5 thinks between steps. The API returns that as thinking blocks, which must go back unchanged. Most
  OpenAI-style bridges drop them.
- **It is cheap.** A step sends the whole conversation again; a cached token costs a tenth. In a measured run a step added a few thousand new
  tokens to 50,000-140,000 cached ones, and the whole model cost $0.23.
- **Its limits are handled**: cut replies, refusals, the context window, the cost.

The two routes were not compared on the same modeling task; these are reasons from how the APIs work, not a measured score.

## What each route does

Both routes give the model the same tools, checks, coverage rounds and reviews, and guard the run in the same way:

- text without a tool call: the model is reminded, twice in a run;
- a reply cut at `--max-tokens`: its calls are not run, and the model is told;
- 3 steps left: the model is told; steps used up: a `max_steps` event;
- the context window is full, or `--context-budget` is passed: earlier turns are shortened, the current files are sent again;
- `--max-usd` (a model that is not in `_PRICES` needs `--prices` for it), and `transcript.jsonl` with every step;
- overload, server errors and lost connections are tried again, up to five times.

What differs:

| | anthropic | openai |
|---|---|---|
| Reasoning between steps | thinking blocks, sent back unchanged | whatever fields the server puts in its message |
| Thinking control | `--effort` | `--reasoning-effort` |
| `temperature` | not sent to newer models, which refuse it | 0 |
| Prompt cache | asked for (`--cache on`) | up to the server |
| Wrong tool arguments | the API delivers them parsed | repaired when the meaning is clear (an object sent as text), else explained to the model (`_openai_call`) |
| No answer within `MODELING_HTTP_TIMEOUT` (600 s) | tried again | ends the run: raise the limit for a slow model |

## Settings for a local server

- **Context window.** The first prompt alone is long (the guides, the tools and the files), and the conversation grows from there. Give the server
  as large a window as it can hold. Some servers (Ollama by default) cut a prompt that is too long without an error; the loop cannot notice that.
- **`--max-tokens`** and the prompt must fit in the window together. The default is 32768, so lower it for a small window.
- **Tool calls** must be switched on in the server (llama.cpp: `--jinja`; vLLM: `--enable-auto-tool-choice` and a parser for the model).

## Merging your harness

Both routes are one function with the same arguments, `_run_openai_loop` and `_run_anthropic_loop`:

    (args, system_prompt, user_prompt, exec_tool, log_ev) -> None

- `exec_tool(name, arguments) -> (done, text)` runs a tool. `done` means the model called `finish` and every check passed: return.
  All modeling rules live behind this function. A harness that calls it gets them for free and should not copy them.
- `_tools(args, anthropic=False)` gives the tool definitions in OpenAI form.
- `log_ev(dict)` writes one line to `agent_trace.jsonl`; `_transcript(args, dict)` writes the full text of a step.
- Set `args._step` each step, so that `progress.jsonl` has the step number.

**Bring your code into `_run_openai_loop`; leave `_run_anthropic_loop` as it is.** Do not merge the two into one: they have different message
formats and different rules, and a shared version would bring `temperature` or shortened messages to Claude. What they share is already in small
functions (`_post`, `_nudge`, `_cut_note`, `_cap_reached`, `_spend`).

Look in your harness for what is still missing here: knowledge of your server and model. Examples are extra request fields, a tool-call format that
the server does not parse (calls written as text), or a wrong argument that your model sends often. The last belongs in `_openai_call`.

## Keep these when you merge

1. For Claude the conversation only grows, and `system` and `tools` never change. Both the reasoning and the cache depend on it.
2. When earlier turns must be shortened, drop **all** thinking blocks at the same time (`_drop_thinking`), and do it rarely (`COMPACT_EVERY`).
3. Haiku 5.5 gets no `temperature`, `top_p`, `top_k` or `budget_tokens`: the API refuses them. For local models `temperature: 0` is fine.
4. `--max-tokens` is generous on purpose: thinking counts toward it, and unused tokens cost nothing. A limit of 4,000 made reviews come back empty.
5. Never run a tool call from a reply that was cut off. Half a `write_files` would overwrite good files.
6. Results of one reply go back together, in one message (Anthropic); one `tool` message per call (OpenAI).
   Tool arguments that stay in the conversation must be valid JSON: some servers parse them again with every request.
7. A failed check is an answer to the model, not an exception. Say what is wrong and how to fix it.
8. Prices change by model, and Haiku 5.5 costs five times as much for a prompt over 100,000 tokens. Update `_PRICES` or pass `--prices`.
9. `finish` is a request. Code decides whether the run is done.

## Test it

    python3 -m pytest -q tools/modeling_loop --ignore=tools/modeling_loop/test_replay_round.py

No model is needed. The tests that use the `api` fixture play back replies from a stand-in server, for both routes; add what your server does differently.
