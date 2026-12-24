#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/tests/out"
mkdir -p "$OUT"

echo "=== pass 1 · diagnostic fixtures and live recovery ==="
AIOS_RUN_ID=run1 AIOS_DIAGNOSTICS=1 "$ROOT/tests/run-all.sh"
cp "$OUT/qemu-x86_64-run1.log" "$OUT/qemu-x86_64-run1.preserved.log"
cp "$OUT/qemu-aarch64-run1.log" "$OUT/qemu-aarch64-run1.preserved.log"

echo "=== pass 2 · normal service ==="
AIOS_RUN_ID=run2 AIOS_DIAGNOSTICS=0 "$ROOT/tests/run-all.sh"
cp "$OUT/qemu-x86_64-run2.log" "$OUT/qemu-x86_64-run2.preserved.log"
cp "$OUT/qemu-aarch64-run2.log" "$OUT/qemu-aarch64-run2.preserved.log"

echo "both passes succeeded"
echo "preserved logs:"
ls -l "$OUT"/qemu-*-run*.log
git rev-parse HEAD
sha256sum "$ROOT/Cargo.lock" "$ROOT"/target/*-unknown-uefi/release/*.efi "$OUT"/*preserved.log

# Run the same tree on both guests concurrently for formal qualification.
if [[ "${GITHUB_REF_NAME:-}" == qualification/* || "${AIOS_QUALIFY:-0}" == 1 ]]; then
  export AIOS_RUN_ID=soak AIOS_SOAK_SECONDS=1800 AIOS_DIAGNOSTICS=0
  "$ROOT/tests/qemu-x86_64.sh" &
  x86=$!
  "$ROOT/tests/qemu-aarch64.sh" &
  arm=$!
  failed=0
  wait "$x86" || failed=1
  wait "$arm" || failed=1
  sha256sum "$OUT"/qemu-*-soak.log
  exit "$failed"
fi
