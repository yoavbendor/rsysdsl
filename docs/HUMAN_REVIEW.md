# Reviewing rsysdsl by hand

AI agents wrote this library, and tests and AI reviews have missed real mistakes in it: the
[architecture review](plans/2026-12-25-architecture/REVIEW.md) lists wrong results that every check had passed. So this
guide asks a person to do two things: read the small part that everything else is judged by, and try to break the rest.
You need to read Rust. You do not need to know SysML.

## Read the trusted core

These files decide what is right. A mistake here makes a wrong model look right. The other code (pages,
simulators, commands) uses them, or fails where one can see it. The order is by what else would find a mistake: least first.

| | File | It decides | Ask while reading |
| --- | --- | --- | --- |
| 1 | [`expr_eval.rs`](../crates/sysml-analyze/src/expr_eval.rs) | the value of each formula, and whether a requirement holds | What happens with a missing value, an unknown name, a division by zero? None of them may end as "pass". |
| 2 | [`audit.rs`](../crates/sysml-analyze/src/audit.rs) | whether the model passes | Is there a way to `ok: true` with nothing checked? |
| 3 | [`readiness.rs`](../crates/sysml-analyze/src/audit/readiness.rs) | which phase the model has reached | Is there a gap that blocks no phase? |
| 4 | [`requirement_checks.rs`](../crates/sysml-analyze/src/requirement_checks.rs) | what the audit says of a requirement that the design breaks | Can a broken or unreadable requirement end without a finding? |
| 5 | [`verdict.rs`](../crates/sysml-ir/src/verdict.rs) | pass, fail or unknown, for every report | Does "unknown" ever turn into "pass" when results are combined? |
| 6 | [`scope.rs`](../crates/sysml-ir/src/scope.rs) | which definition a name means | Two packages with a `Motor`: which one, and who is told when it is unclear? |
| 7 | [`units.rs`](../crates/sysml-core/src/units.rs) | units, their factors, and what may be added or compared | Are the factors those of the SI? Is a prefix (`m`, `k`, `M`) ever mistaken for a unit? |
| 8 | [`quantity.rs`](../crates/sysml-core/src/quantity.rs) | numbers with a unit while a model runs | Is the unit compared before the number is used? |
| 9 | [`one_unit.rs`](../crates/sysml-macros/src/one_unit.rs) | where compiled code converts (`kg + g`) | Can two units meet without a conversion or an error? |
| 10 | [`expr_transpile.rs`](../crates/sysml-macros/src/expr_transpile.rs) | that a Rust expression and its SysML text mean the same | Precedence, integer division, `!`, `as`: same result on both sides, or refused? |
| 11 | [`expr.rs`](../crates/sysml-ir/src/expr.rs) | how a SysML expression is read | Is the order of operations the one of SysML? Is anything skipped without an error? |
| 12 | [`bfs.rs`](../crates/sysml-sim/src/bfs.rs) | which states a system can reach | When it stops early, does it say "unknown"? |
| 13 | [`structure.rs`](../crates/sysml-emit/src/structure.rs) | the SysML text of parts, ports and connections | Skim it: another project's parser reads this text, and the round trip compares it. Is any field of the model never written? |
| 14 | [`requirements.rs`](../crates/sysml-emit/src/requirements.rs) | the SysML text of requirements and calculations | The same. |

About 6,100 lines without comments and tests. The first five are 1,600: start there if you have a morning.

When a file is good, sign it. When it is not, open an issue, however small.

```sh
scripts/reviewed.py --sign crates/sysml-ir/src/verdict.rs "Your Name"
scripts/reviewed.py          # who reviewed what, and what changed since
```

A signature holds for the content you saw. After a change the script shows the difference to look at. An AI agent must not sign.

## Try to break it

Each of these must be noticed. If one is not, that is a finding.

| Do this | This must happen |
| --- | --- |
| Change a factor or an operator in a core file, then `cargo test --workspace` | a test fails. CI plants such bugs every week in files 2, 3, 6, 7 and 11; the ones no test notices are in [`planted-bugs.txt`](../tests/planted-bugs.txt), each with the reason |
| `rsysdsl new trial --dir /tmp/trial`, then give an attribute a wrong unit, name a requirement that does not exist, or remove a port that is connected | `cargo build` refuses it and names the line |
| Remove a `satisfy` line from it | `rsysdsl check /tmp/trial` fails and says how to fix it |
| Misspell a name in a formula of a `.sysml` file | `rsysdsl validate --strict --stdlib FILE` fails and names it |
| Bind a part's value to a requirement (`bind(...)` in its `satisfy`), and set the limit below that value | `rsysdsl check` fails with `requirement-fails` and says by how much |
| Change one number in an example model | `scripts/golden.py` lists every output that changed |

We did each of these before we wrote it down, and the limit was not noticed: `check` said nothing. So do what we
did not think of. That is worth more than the table.

## Judge the evidence

- **Independent judges.** The SysML text is read by [Open-MBEE/sysml-toolkit](https://github.com/Open-MBEE/sysml-toolkit) with the
  official OMG library; neither is ours. The largest test model is Airbus' Apollo 11.
- **Tests by the same author** can share the author's mistake. So look at what a test expects, not only that it is green:
  `crates/sysml-lift/tests/agreement.rs` (Rust and SysML give the same numbers) and
  `crates/sysml-analyze/tests/audit_gates.rs` (one fault at a time) are the two to read.
- **Every change has its reason.** One purpose for each commit; the pull requests say what was tested and what is still open.

## What a pass does not mean

- That the model describes the real system. The numbers in it are as good as their source; `rsysdsl tbd` lists the open ones.
- That the simulators are exact. The network simulator is checked against its own rules and recordings, not against hardware.
- That the library is qualified for safety work. ISO 26262 asks for a tool qualification, which nobody has done.
