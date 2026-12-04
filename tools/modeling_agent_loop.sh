#!/usr/bin/env bash
# Closed-loop Big-Brain (`Claude Haiku`, corporate `GPT-6-Luna`, `Gemini`) modeling agent
# driving `docmem` + `rsysdsl` with unified full trace logging (Python 3 stdlib only).
#
# Examples:
#   # 1. Corporate OpenAI-compatible gateway (e.g. GPT-6-Luna or Haiku via token-cmd):
#   export DOCMEM_AUTH=token-cmd DOCMEM_TOKEN_CMD="corp-auth get-token"
#   export DOCMEM_API_BASE="https://llm.corp.example/v1"
#   ./tools/modeling_agent_loop.sh \
#     --kb "$HOME/.local/share/docmem/kb" --scope apollo_11_13 \
#     --crate-dir /tmp/apollo_model --crate-name apollo_11_13 \
#     --log-dir /tmp/apollo_logs --model gpt-6-luna \
#     --goal "Model ONLY Apollo 11 & Apollo 13 with shared Saturn V/CSM/LM parts." \
#     --exclude-note "Exclude Apollo 1, 8, 10, 12, 14, 15, 17."
#
#   # 2. Native Anthropic API (Claude Haiku):
#   export ANTHROPIC_API_KEY="..."
#   ./tools/modeling_agent_loop.sh --provider anthropic --model claude-haiku-4-5 ...
#
#   # 3. Google AI Studio (Gemini Flash):
#   export GEMINI_API_KEY="..."
#   ./tools/modeling_agent_loop.sh --model gemini-flash-latest --reasoning-effort low ...

set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 -u "${SCRIPT_DIR}/modeling_agent_loop.py" "$@"
