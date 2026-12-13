#!/usr/bin/env bash
# One product-line run of the modeling loop, with the knowledge base given as the docmem CLI or as a wiki folder.
# Usage: run.sh <run-id> <apollo|oresat> <docmem|wiki> [model]
# Env: W (work dir, default /home/user/work; KBs at $W/<corpus>/kb, built as in README.md), DOCMEM (checkout),
#      WIKI_ROOT (default /dev/shm/wiki: the wiki is written there, in RAM, by build_wiki.sh), MAX_STEPS (40), EXTRA.
set -u
ID=$1; CORPUS=$2; MODE=$3; MODEL=${4:-claude-haiku-5-5}
W=${W:-/home/user/work}; DOCMEM=${DOCMEM:-/home/user/docmem}; R=$(cd "$(dirname "$0")/../../.." && pwd)
WIKI_ROOT=${WIKI_ROOT:-/dev/shm/wiki}
case $CORPUS in
  oresat)
    SCOPE=oresat; CRATE=oresat_bus; EXCLUDE="Exclude ground stations, outreach events and news posts, and the CANopen object-dictionary YAML files."
    GOAL="Model the OreSat CubeSat product line: one modular OreSat card bus and three satellites built from it, OreSat0 (1U), OreSat0.5 (2U) and OreSat1 (called just 'OreSat' on its page, 2U). Define each card or module once and reuse it across satellites: C3 onboard computer, battery card, solar modules, star tracker, GPS, ADCS, reaction wheels, DxWiFi, CFC processor and CFC sensor, end cards/antenna, frame. Give each satellite exactly the cards it flies, with counts as multiplicity (e.g. solar modules, reaction wheels) and mission-specific differences (processor, card versions, payload) where the sources state them; the cards.csv file of each mission is its authoritative card list. Include key quantitative attributes (radio frequencies, battery capacity, orbit altitude, size) with sources, the main interfaces (CAN bus between cards, radio links), and requirements actually stated, with TBD where no number is given. Aim for roughly 15-25 parts." ;;
  apollo)
    SCOPE=apollo; CRATE=apollo_line; EXCLUDE=""
    GOAL="Model the crewed Apollo flights as a product line. Find out from the knowledge base which crewed Apollo flights there were, which mission types (letters) they belonged to, and which spacecraft and launch-vehicle hardware each type flew. Model the modules (and module variants), the product core, product features, and one product per mission type of the crewed flights, named MissionC, MissionCPrime, MissionD, MissionF, MissionG, MissionH, MissionJ (if the knowledge base gives other types, say so). Every attribute with a value gets a source; anything not found is a TBD with a reason." ;;
  *) echo "corpus must be apollo or oresat"; exit 2 ;;
esac
KBARGS=()
if [ "$MODE" = wiki ]; then KBARGS=(--kb-mode wiki --wiki-dir "$WIKI_ROOT/$CORPUS/$SCOPE"); fi
mkdir -p "$W/runs/$ID"
cd "$DOCMEM"
ANTHROPIC_API_KEY="$EVAL_ANTHROPIC_API_KEY" DOCMEM_TOOL_TIMEOUT=600 CARGO_PROFILE_DEV_DEBUG=0 \
"$DOCMEM/.venv/bin/python" "$R/tools/modeling_loop/modeling_agent_loop.py" --provider anthropic \
  --api-base https://api.anthropic.com --model "$MODEL" --max-steps "${MAX_STEPS:-40}" ${EXTRA:-} --coverage on --cache on \
  --product-line on --kb "$W/$CORPUS/kb" --scope "$SCOPE" "${KBARGS[@]}" --crate-dir "$W/models/$ID" --crate-name "$CRATE" \
  --rsysdsl-repo "$R" --log-dir "$W/runs/$ID" --goal "$GOAL" ${EXCLUDE:+--exclude-note "$EXCLUDE"} \
  > "$W/runs/$ID/console.log" 2>&1
echo "EXIT $?" >> "$W/runs/$ID/console.log"
