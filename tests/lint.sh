#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
cargo fmt --all -- --check
cargo clippy --workspace --exclude aios-boot --all-targets --offline -- -D warnings
cargo clippy -p aios-kernel -p aios-boot -p aios-runtime -p aios-contracts --target x86_64-unknown-uefi --offline -- -D warnings
cargo clippy -p aios-kernel -p aios-boot -p aios-runtime -p aios-contracts --target aarch64-unknown-uefi --offline -- -D warnings
