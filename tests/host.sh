#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
"$ROOT/tests/toolchain.sh"
cargo test --workspace --exclude aios-boot --offline --frozen
