#!/usr/bin/env bash
# Run the modeling lifecycle (LIFECYCLE.md) unattended on one project; see docs/HANDOFF_LIFECYCLE.md.
#
#   AGENT_CMD="claude -p --model haiku --dangerously-skip-permissions" \
#     tools/modeling_loop/lifecycle_run.sh /work/product_model --wiki /work/wiki [--review human] [--max-rounds 10]
#
# AGENT_CMD gets each prompt on stdin, in the project folder. JUDGE_CMD (optional) is the judge's command.
# Exit codes: 0 done, 2 first model stuck, 3 a step repeats without progress, 4 waiting for a human reviewer,
# 5 no agent command. Rerun the same command to resume.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
if [[ -z "${RSYSDSL_BIN:-}" && ! -x "$REPO_ROOT/target/release/rsysdsl" ]]; then
  echo "building rsysdsl (target/release/rsysdsl) ..." >&2
  (cd "$REPO_ROOT" && cargo build -q --release -p sysml-cli)
fi
exec python3 "$SCRIPT_DIR/lifecycle_run.py" "$@"
