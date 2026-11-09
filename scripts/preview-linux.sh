#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -s) == Linux ]] || { echo 'Run this preview inside Linux.' >&2; exit 1; }
cargo build --release --locked
export PURE_OFFICE_HOME="${PURE_OFFICE_HOME:-$(mktemp -d "${TMPDIR:-/tmp}/pureoffice-linux-preview.XXXXXX")}"
printf 'Preview library: %s\n' "$PURE_OFFICE_HOME"
exec "${CARGO_TARGET_DIR:-target}/release/pureoffice"
