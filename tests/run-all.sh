#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/tests/toolchain.sh"
"$ROOT/tests/host.sh"
"$ROOT/tests/lint.sh"
"$ROOT/tests/qemu-x86_64.sh"
"$ROOT/tests/qemu-aarch64.sh"
