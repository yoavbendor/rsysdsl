#!/usr/bin/env bash
# Test suite on a compiler other than the pinned one (CI: the oldest and the newest we support).
#
# The snapshots in crates/*/tests/ui/*.stderr hold the pinned compiler's exact text, and other
# versions word their own notes differently. What must not change is that a bad model is refused, and
# that the refusal says what we say: the `error` lines. So this runs the suite with trybuild writing
# the snapshots anew (a model that compiles still fails the test), then compares the error lines.
# It also fails if our macros make the compiler warn in the user's crate.
#
# Usage: scripts/check-refusals.sh [packages as for cargo test, default: --workspace]
#        The working tree's snapshots must be committed; they are restored at the end.
set -euo pipefail
cd "$(dirname "$0")/.."
snapshots=(crates/*/tests/ui/*.stderr)

if ! git diff --quiet HEAD -- "${snapshots[@]}"; then
  echo "error: commit or restore the changed snapshots first" >&2
  exit 2
fi
trap 'git checkout --quiet HEAD -- "${snapshots[@]}"' EXIT

TRYBUILD=overwrite scripts/test-side-by-side.py "${@:---workspace}"

failed=0
for file in "${snapshots[@]}"; do
  expected=$(git show "HEAD:$file" | grep '^error' || true)
  found=$(grep '^error' "$file" || true)
  if [ "$expected" != "$found" ]; then
    echo "DIFFERENT REFUSAL: $file"
    diff <(echo "$expected") <(echo "$found") || true
    failed=1
  fi
  if grep -q '^warning' "$file" && ! git show "HEAD:$file" | grep -q '^warning'; then
    echo "NEW WARNING in the user's crate: $file"
    grep -A3 '^warning' "$file"
    failed=1
  fi
done
[ "$failed" = 0 ] && echo "ok: ${#snapshots[@]} refusals say the same on $(rustc --version)"
exit "$failed"
