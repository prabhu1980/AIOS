#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
"$ROOT/tests/toolchain.sh"
"$ROOT/tests/boundary.sh"
cargo fmt --all -- --check
for target in x86_64-unknown-uefi aarch64-unknown-uefi; do
  cargo clippy -p aios-pranamaya --target "$target" --offline --frozen -- -D warnings
  cargo clippy -p aios-boot --features diagnostics --target "$target" --offline --frozen -- -D warnings
done
cargo clippy --workspace --exclude aios-boot --all-targets --offline --frozen -- -D warnings
cargo clippy -p aios-kernel -p aios-boot -p aios-runtime -p aios-contracts -p aios-vijnanamaya -p aios-manomaya --target x86_64-unknown-uefi --offline --frozen -- -D warnings
cargo clippy -p aios-kernel -p aios-boot -p aios-runtime -p aios-contracts -p aios-vijnanamaya -p aios-manomaya --target aarch64-unknown-uefi --offline --frozen -- -D warnings
