# Provenance — Open-MBEE `sysmlv2-syntax` & `sysmlv2-model`

- **Upstream repository:** https://github.com/Open-MBEE/sysml-toolkit
- **Pinned commit:** `c8d256bdf6638d3f867e61850df332da43a0f9e9` (`v0.13.0`)
- **License:** Apache-2.0 (see [`LICENSE`](LICENSE))
- **Why vendored:** The upstream git repository defines a 2.1 GB git submodule (`spec-refs/SysML-v2-Release`), causing Cargo git fetches to stall or fail on corporate/fenced networks. Vendoring only `crates/sysmlv2-syntax` and `crates/sysmlv2-model` eliminates all git submodule fetches while preserving the exact Open-MBEE parser and semantic validation oracle.

## Local patches

- `sysmlv2-model/src/json.rs`, `UsageDetail::ForLoop`: the body of `for i in ...` gets a scope that
  holds `i`. Before, `i` in the body was reported as an unresolved reference.
- `sysmlv2-syntax/src/print.rs`, `ExprKind::Unary`: a unary operand keeps its parentheses. Before, `-(-x)` was
  written as `--x`, which the parser refuses.
- `sysmlv2-syntax/src/parser.rs`, `parse_member`: a member that read no token is refused. Before, a line
  that starts with `defined` and has no `by` was read for ever, until the memory was full.
- `sysmlv2-model/src/json/implied.rs`, `SPELLED_RELATIONSHIPS`: lists `Redefinition`. Without it the plans
  of the OMG library were never stored in the cache, without a message, and every run made them again:
  half of a strict check. The cache's version (`prepared.rs`, `MAGIC`) went up with it.
- `sysmlv2-syntax/src/parser.rs`, `(a, )`: a sequence of one is that one, as it is for `(a)`.
