#!/usr/bin/env bash
# Keep one open issue while `main` is red (CI job `report-main`): opened by the first failed run,
# commented on by the next ones, closed by the first run that passes. The nightly run gives a TITLE of its own.
#
# Usage: scripts/report-main.sh green|red RUN_URL COMMIT FAILED_JOBS     (needs `gh` and GH_TOKEN)
set -euo pipefail
state=$1 run=$2 commit=$3 jobs=${4:-}
title=${TITLE:-main is red}

issue=$(gh issue list --state open --search "\"$title\" in:title" --json number,title \
  --jq "[.[] | select(.title == \"$title\")][0].number // empty")

if [ "$state" = green ]; then
  [ -z "$issue" ] || gh issue close "$issue" --comment "Green again at $commit: $run"
  exit 0
fi
body="Failed at $commit: $jobs"$'\n\n'"$run"
if [ -n "$issue" ]; then
  gh issue comment "$issue" --body "$body"
else
  gh issue create --title "$title" --body "$body"
fi
