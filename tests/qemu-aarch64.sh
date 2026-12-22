#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=qemu-common.sh
source "$ROOT/tests/qemu-common.sh"
cd "$ROOT"

OUT="$ROOT/tests/out"
mkdir -p "$OUT"
SUFFIX="$(run_suffix)"
LOG="$OUT/qemu-aarch64${SUFFIX}.log"
IMG="$OUT/aios-aarch64${SUFFIX}.img"
FW="$OUT/fw-aarch64"
mkdir -p "$FW"

CODE="${AAVMF_CODE:-/usr/share/AAVMF/AAVMF_CODE.fd}"
VARS_SRC="${AAVMF_VARS:-/usr/share/AAVMF/AAVMF_VARS.fd}"
if [[ ! -f "$CODE" ]]; then
  CODE="/usr/share/qemu-efi-aarch64/QEMU_EFI.fd"
fi
if [[ -f "$VARS_SRC" ]]; then
  cp "$VARS_SRC" "$FW/AAVMF_VARS.fd"
  chmod u+w "$FW/AAVMF_VARS.fd"
fi

cargo build -p aios-boot --release --target aarch64-unknown-uefi --offline --frozen
make_esp "$IMG" "$ROOT/target/aarch64-unknown-uefi/release/aios-boot.efi" "BOOTAA64.EFI"

rm -f "$LOG"
if [[ -f "$FW/AAVMF_VARS.fd" && -f "$CODE" && "$CODE" == *AAVMF* ]]; then
  qemu-system-aarch64 \
    -machine virt -cpu cortex-a72 -m 512M \
    -drive if=pflash,format=raw,readonly=on,file="$CODE" \
    -drive if=pflash,format=raw,file="$FW/AAVMF_VARS.fd" \
    -drive if=none,id=esp,format=raw,file="$IMG" \
    -device virtio-blk-device,drive=esp \
    -display none -serial file:"$LOG" -monitor none -no-reboot \
    >/dev/null 2>"$OUT/qemu-aarch64${SUFFIX}.err" &
else
  qemu-system-aarch64 \
    -machine virt -cpu cortex-a72 -m 512M \
    -bios "$CODE" \
    -drive if=none,id=esp,format=raw,file="$IMG" \
    -device virtio-blk-device,drive=esp \
    -display none -serial file:"$LOG" -monitor none -no-reboot \
    >/dev/null 2>"$OUT/qemu-aarch64${SUFFIX}.err" &
fi
pid=$!

if ! wait_for_complete "$LOG" "$pid" 60; then
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  echo "AArch64 QEMU boot did not complete" >&2
  cat "$LOG" >&2 || true
  cat "$OUT/qemu-aarch64${SUFFIX}.err" >&2 || true
  exit 1
fi

kill "$pid" 2>/dev/null || true
wait "$pid" 2>/dev/null || true
require_markers "$LOG"
echo "AArch64 QEMU seed loop verified"
cat "$LOG"
