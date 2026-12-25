#!/usr/bin/env bash
# Build the live simulation pages on a machine with no network access at run time.
#
#   scripts/build-sim-pages.sh [OUT_DIR]        # default OUT_DIR: target/sim-live
#
# Uses an existing rsysdsl-examples binary when RSYSDSL_BIN is set. Otherwise it builds it with
# cargo; on a gated network, run once where crates can be fetched (or vendor them first with
# `cargo vendor`) and then this script works with CARGO_NET_OFFLINE=true.
# Each page is one self-contained HTML file: open it in any browser, no server or internet.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-$ROOT_DIR/target/sim-live}"

if [[ -n "${RSYSDSL_BIN:-}" ]]; then
  RSYSDSL="$RSYSDSL_BIN"
else
  echo "[1/2] Building rsysdsl-examples..." >&2
  cargo build -q --release -p showcase --manifest-path "$ROOT_DIR/Cargo.toml"
  RSYSDSL="$ROOT_DIR/target/release/rsysdsl-examples"
fi

if [[ ! -x "$RSYSDSL" ]]; then
  echo "error: rsysdsl-examples binary not executable at '$RSYSDSL'" >&2
  exit 2
fi

echo "[2/2] Running every showcase simulation into $OUT_DIR ..." >&2
"$RSYSDSL" sim-view --all --out "$OUT_DIR"
echo "Open $OUT_DIR/index.html in a browser." >&2
