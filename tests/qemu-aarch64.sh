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

build_guest aarch64-unknown-uefi
make_esp "$IMG" "$ROOT/target/aarch64-unknown-uefi/release/aios-boot.efi" "BOOTAA64.EFI"

if [[ -f "$FW/AAVMF_VARS.fd" && -f "$CODE" && "$CODE" == *AAVMF* ]]; then
  firmware=(
    -drive if=pflash,format=raw,readonly=on,file="$CODE"
    -drive if=pflash,format=raw,file="$FW/AAVMF_VARS.fd"
  )
else
  firmware=(-bios "$CODE")
fi

run_guest aarch64 "$LOG" qemu-system-aarch64 \
  -machine virt -cpu cortex-a72 -m 512M "${firmware[@]}" \
  -drive if=none,id=esp,format=raw,file="$IMG" \
  -device virtio-blk-device,drive=esp
