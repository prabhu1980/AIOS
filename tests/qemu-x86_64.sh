#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=qemu-common.sh
source "$ROOT/tests/qemu-common.sh"
cd "$ROOT"

OUT="$ROOT/tests/out"
mkdir -p "$OUT"
SUFFIX="$(run_suffix)"
LOG="$OUT/qemu-x86_64${SUFFIX}.log"
IMG="$OUT/aios-x86_64${SUFFIX}.img"
FW="$OUT/fw-x86_64"
mkdir -p "$FW"

CODE="${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}"
VARS_SRC="${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}"
if [[ ! -f "$CODE" ]]; then
  CODE="/usr/share/ovmf/OVMF.fd"
fi
cp "$VARS_SRC" "$FW/OVMF_VARS.fd"
chmod u+w "$FW/OVMF_VARS.fd"

cargo build -p aios-boot --release --target x86_64-unknown-uefi --offline --frozen
make_esp "$IMG" "$ROOT/target/x86_64-unknown-uefi/release/aios-boot.efi" "BOOTX64.EFI"

rm -f "$LOG"
qemu-system-x86_64 \
  -machine q35 -m 256M \
  -drive if=pflash,format=raw,readonly=on,file="$CODE" \
  -drive if=pflash,format=raw,file="$FW/OVMF_VARS.fd" \
  -drive if=none,id=esp,format=raw,file="$IMG" \
  -device virtio-blk-pci,drive=esp \
  -display none -serial file:"$LOG" -monitor none -no-reboot \
  >/dev/null 2>"$OUT/qemu-x86_64${SUFFIX}.err" &
pid=$!

if ! wait_for_complete "$LOG" "$pid" 40; then
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  echo "x86_64 QEMU boot did not complete" >&2
  cat "$LOG" >&2 || true
  cat "$OUT/qemu-x86_64${SUFFIX}.err" >&2 || true
  exit 1
fi

kill "$pid" 2>/dev/null || true
wait "$pid" 2>/dev/null || true
require_markers "$LOG"
echo "x86_64 QEMU seed loop verified"
cat "$LOG"
