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

build_guest x86_64-unknown-uefi
make_esp "$IMG" "$ROOT/target/x86_64-unknown-uefi/release/aios-boot.efi" "BOOTX64.EFI"

run_guest x86_64 "$LOG" qemu-system-x86_64 \
  -machine q35 -m 256M \
  -drive if=pflash,format=raw,readonly=on,file="$CODE" \
  -drive if=pflash,format=raw,file="$FW/OVMF_VARS.fd" \
  -drive if=none,id=esp,format=raw,file="$IMG" \
  -device virtio-blk-pci,drive=esp
