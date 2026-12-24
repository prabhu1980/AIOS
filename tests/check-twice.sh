#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/tests/out"
mkdir -p "$OUT"

echo "=== pass 1 ==="
AIOS_RUN_ID=run1 "$ROOT/tests/run-all.sh"
cp "$OUT/qemu-x86_64-run1.log" "$OUT/qemu-x86_64-run1.preserved.log"
cp "$OUT/qemu-aarch64-run1.log" "$OUT/qemu-aarch64-run1.preserved.log"

echo "=== pass 2 ==="
AIOS_RUN_ID=run2 "$ROOT/tests/run-all.sh"
cp "$OUT/qemu-x86_64-run2.log" "$OUT/qemu-x86_64-run2.preserved.log"
cp "$OUT/qemu-aarch64-run2.log" "$OUT/qemu-aarch64-run2.preserved.log"

echo "both passes succeeded"
echo "preserved logs:"
ls -l "$OUT"/qemu-*-run*.log
git rev-parse HEAD
sha256sum "$ROOT/Cargo.lock" "$ROOT"/target/*-unknown-uefi/release/*.efi "$OUT"/*preserved.log
