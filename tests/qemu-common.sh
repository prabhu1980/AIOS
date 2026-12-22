#!/usr/bin/env bash
# Shared helpers for Cycle 1 QEMU boots.

require_markers() {
  local log="$1"
  local markers=(
    "AIOS 0.1 Anandamaya core"
    "stillness: armed"
    "cadence rings: reflex vital intelligence background"
    "IPC round-trip ok"
    "stream buffer zero-copy ok"
    "introspection published"
    "user record persisted"
    "fault injected"
    "supervisor detected fault"
    "recovery restart"
    "health verified"
    "AIOS status: sample entity healthy after bounded restart"
    "stillness: enter"
    "AIOS_CYCLE1_COMPLETE"
  )
  local marker
  for marker in "${markers[@]}"; do
    if ! grep -F -q "$marker" "$log"; then
      echo "missing marker: $marker" >&2
      echo "---- serial log ----" >&2
      cat "$log" >&2
      return 1
    fi
  done
}

make_esp() {
  local image="$1"
  local efi_src="$2"
  local efi_dst="$3"
  local work
  work="$(mktemp -d)"
  mkdir -p "$work/EFI/BOOT" "$work/EFI/AIOS"
  cp "$efi_src" "$work/EFI/BOOT/$efi_dst"
  # Slot B is reserved; Cycle 1 copies the same image so the A/B layout exists.
  cp "$efi_src" "$work/EFI/AIOS/BOOTB.EFI"
  rm -f "$image"
  dd if=/dev/zero of="$image" bs=1M count=64 status=none
  mkfs.vfat -F 32 "$image" >/dev/null
  mcopy -i "$image" -s "$work/EFI" ::/
  rm -rf "$work"
}

wait_for_complete() {
  local log="$1"
  local pid="$2"
  local seconds="$3"
  local i
  for i in $(seq 1 "$seconds"); do
    if [[ -f "$log" ]] && grep -F -q "AIOS_CYCLE1_COMPLETE" "$log"; then
      return 0
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
      return 1
    fi
    sleep 1
  done
  return 1
}
