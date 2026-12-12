#!/usr/bin/env bash
# Write the wiki of one corpus's scope into RAM: docmem export, then docmem vault with Related links.
# Usage: build_wiki.sh <apollo|oresat>   Env: W, DOCMEM, WIKI_ROOT (/dev/shm/wiki), RELATED (5), MIN_SIM (0.75)
set -eu
CORPUS=$1; SCOPE=$CORPUS
W=${W:-/home/user/work}; DOCMEM=${DOCMEM:-/home/user/docmem}; WIKI_ROOT=${WIKI_ROOT:-/dev/shm/wiki}
D=$DOCMEM/.venv/bin/docmem; TMP=$WIKI_ROOT/.export-$CORPUS
rm -rf "$TMP" "$WIKI_ROOT/$CORPUS"; mkdir -p "$WIKI_ROOT"
$D export --db "$W/$CORPUS/kb" "$SCOPE" "$TMP" --quiet
$D vault "$TMP" "$WIKI_ROOT/$CORPUS" --db "$W/$CORPUS/kb" --related "${RELATED:-5}" --min-sim "${MIN_SIM:-0.75}"
rm -rf "$TMP"
