#!/usr/bin/env bash
# One run of the modeling loop on the OreSat KB (docmem docs/eval/2026-12-06-product-corpora/oresat_runs/build_kb.sh).
# Usage: run.sh <run-id> <model> <product-line on|off> [scope]
# Env: W (work dir, default /home/user/work), DOCMEM (docmem checkout, default /home/user/docmem),
#      MAX_STEPS (default 40), EXTRA (more loop flags, e.g. "--max-usd 20"; "--context-budget 2M" to compact before the model's window).
set -u
ID=$1; MODEL=$2; PL=$3; SCOPE=${4:-oresat}
W=${W:-/home/user/work}; DOCMEM=${DOCMEM:-/home/user/docmem}; R=$(cd "$(dirname "$0")/../../.." && pwd)
mkdir -p "$W/runs/$ID"
cd "$DOCMEM"
ANTHROPIC_API_KEY="$EVAL_ANTHROPIC_API_KEY" DOCMEM_TOOL_TIMEOUT=600 CARGO_PROFILE_DEV_DEBUG=0 \
"$DOCMEM/.venv/bin/python" "$R/tools/modeling_loop/modeling_agent_loop.py" --provider anthropic \
  --api-base https://api.anthropic.com --model "$MODEL" --max-steps "${MAX_STEPS:-40}" ${EXTRA:-} --coverage on --cache on \
  --product-line "$PL" --kb "$W/oresat/kb" --scope "$SCOPE" --crate-dir "$W/models/$ID" --crate-name oresat_bus \
  --rsysdsl-repo "$R" --log-dir "$W/runs/$ID" \
  --goal "Model the OreSat CubeSat product line: one modular OreSat card bus and three satellites built from it, OreSat0 (1U), OreSat0.5 (2U) and OreSat1 (called just 'OreSat' on its page, 2U). Define each card or module once and reuse it across satellites: C3 onboard computer, battery card, solar modules, star tracker, GPS, ADCS, reaction wheels, DxWiFi, CFC processor and CFC sensor, end cards/antenna, frame. Give each satellite exactly the cards it flies, with counts as multiplicity (e.g. solar modules, reaction wheels) and mission-specific differences (processor, card versions, payload) where the sources state them; the cards.csv file of each mission is its authoritative card list. Include key quantitative attributes (radio frequencies, battery capacity, orbit altitude, size) with sources, the main interfaces (CAN bus between cards, radio links), and requirements actually stated, with TBD where no number is given. Aim for roughly 15-25 parts." \
  --exclude-note "Exclude ground stations, outreach events and news posts, and the CANopen object-dictionary YAML files." \
  > "$W/runs/$ID/console.log" 2>&1
echo "EXIT $?" >> "$W/runs/$ID/console.log"
