#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
echo "=== pass 1 ==="
"$ROOT/tests/run-all.sh"
echo "=== pass 2 ==="
"$ROOT/tests/run-all.sh"
echo "both passes succeeded"
