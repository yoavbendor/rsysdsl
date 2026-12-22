#!/usr/bin/env bash
# Reusable wrapper (run from the rsysdsl repo root) to run a Big-Brain modeling agent (Claude Haiku, corporate GPT-6-Luna,
# or Gemini) driving `docmem` + `rsysdsl` with unified full trace logging.
#
# Examples:
#   # 1. Corporate OpenAI-compatible gateway (e.g. GPT-6-Luna or Haiku via token-cmd):
#   export DOCMEM_AUTH=token-cmd DOCMEM_TOKEN_CMD="corp-auth get-token"
#   export DOCMEM_API_BASE="https://llm.corp.example/v1"
#   ./tools/modeling_loop/modeling_agent_loop.sh \
#     --kb "$HOME/.local/share/docmem/kb" --scope product_line \
#     --crate-dir /tmp/product_model --crate-name product_line \
#     --log-dir /tmp/product_logs --model gpt-6-luna \
#     --goal "Model the product line in scope product_line: shared definitions, variants and units." \
#     --exclude-note "Exclude the legacy product family."
#
#   # 2. Native Anthropic API (Claude Haiku):
#   export ANTHROPIC_API_KEY="..."
#   ./tools/modeling_loop/modeling_agent_loop.sh --provider anthropic --model claude-haiku-5-5 --effort high ...
#
#   # 3. Google AI Studio (Gemini Flash):
#   export GEMINI_API_KEY="..."
#   ./tools/modeling_loop/modeling_agent_loop.sh --model gemini-flash-latest --reasoning-effort low ...

set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# The loop needs a Python with the docmem package installed: $DOCMEM_PYTHON, else docmem's venv in
# $DOCMEM_REPO or a sibling docmem checkout, else python3.
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
DOCMEM_DIR="${DOCMEM_REPO:-$REPO_ROOT/../docmem}"
PYTHON="${DOCMEM_PYTHON:-$DOCMEM_DIR/.venv/bin/python}"
if [[ ! -x "$PYTHON" ]]; then
  PYTHON="python3"
fi
exec "$PYTHON" -u "${SCRIPT_DIR}/modeling_agent_loop.py" "$@"
