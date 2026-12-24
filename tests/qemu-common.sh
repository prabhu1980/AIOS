#!/usr/bin/env bash
# Shared helpers for Cycle 2 QEMU boots.

require_markers() {
  local log="$1"
  local markers=(
    "boot slot A"
    "boot slot contract: A active, B reserved"
    "AIOS 0.2 Vijnanamaya intuition sheath"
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
    "pramana: admission bounded"
    "pramana: heartbeat live"
    "pramana: ojas budget enforced"
    "viveka: cadence balance ok"
    "pratyaksha: isolated perception ok"
    "vairagya: detachment clean"
    "niscaya: fault injected"
    "niscaya: rung 1 retry"
    "niscaya: rung 2 restart"
    "niscaya: rung 3 quarantine fallback"
    "niscaya: rung 4 ab rollback verdict"
    "niscaya: rung 5 santa"
    "vijnanamaya: intuition verified"
    "AIOS status: vijnanamaya intuition sheath healthy"
    "manomaya: os-immutable sealed"
    "manomaya: viparyaya rejected"
    "manomaya: tvak vak cleared"
    "manomaya: vikalpa deferred"
    "manomaya: smrti journal verified"
    "manomaya: karmendriya cycle ok"
    "manomaya: all indriyas and smrti live"
    "manomaya: nidra scrub ok"
    "manomaya: functional layer verified"
    "AIOS status: manomaya functional sheath healthy"
    "stillness: enter"
    "baremetal: exit_boot_services ok"
    "baremetal: irq timer armed"
    "baremetal: watchdog armed"
    "baremetal: timer irq beats=11"
    "baremetal: kala clock live"
    "stillness: irq wake armed"
    "AIOS_CYCLE2_COMPLETE"
    "AIOS_CYCLE3_COMPLETE"
    "AIOS_CYCLE35_GROUNDED"
  )
  local marker
  local last_line=0
  local line
  for marker in "${markers[@]}"; do
    line="$(grep -n -F -m1 "$marker" "$log" | cut -d: -f1 || true)"
    if [[ -z "$line" ]]; then
      echo "missing marker: $marker" >&2
      echo "---- serial log ----" >&2
      cat "$log" >&2
      return 1
    fi
    if (( line < last_line )); then
      echo "marker out of order: $marker" >&2
      echo "---- serial log ----" >&2
      cat "$log" >&2
      return 1
    fi
    last_line="$line"
  done
  if grep -E -q "panic contained|seed loop failed|vijnanamaya failed|manomaya failed|baremetal failed|watchdog tripped|exception contained|watchdog disable failed" "$log"; then
    echo "unexpected panic or error output" >&2
    echo "---- serial log ----" >&2
    cat "$log" >&2
    return 1
  fi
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
    if [[ -f "$log" ]] && grep -F -q "AIOS_CYCLE35_GROUNDED" "$log"; then
      return 0
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
      return 1
    fi
    sleep 1
  done
  return 1
}

run_suffix() {
  if [[ -n "${AIOS_RUN_ID:-}" ]]; then
    printf '%s' "-${AIOS_RUN_ID}"
  fi
}
