#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# L1 Ānandamaya must stay policy-free, driver-free, and app-name-free.
if grep -R -n -E 'pranamaya|vijnanamaya|vijnana|Discernment|buddhi|pramana|pratibha|vairagya|viveka|niscaya|manomaya|FocusTable|Samkalpa|Indriya|Virtio|scheduler|supervisor|Annamaya|sample entity' kernel/src --include='*.rs'; then
  echo "kernel contains outer-sheath policy or driver names" >&2
  exit 1
fi

python3 - <<'PY'
import tomllib, pathlib, sys
root = pathlib.Path('.')

def deps(crate):
    data = tomllib.loads((root / crate / 'Cargo.toml').read_text(encoding='utf-8'))
    return set((data.get('dependencies') or {}).keys())

kernel = deps('kernel')
vijnanamaya = deps('vijnanamaya')
manomaya = deps('manomaya')
if deps('pranamaya') != {'aios-contracts'}:
    sys.exit('L4 may only depend on contracts')
contracts = deps('contracts')
if kernel != {'aios-contracts'}:
    print(f'kernel production deps must be only aios-contracts, got {kernel}', file=sys.stderr)
    sys.exit(1)
if vijnanamaya != {'aios-contracts'}:
    print(f'vijnanamaya production deps must be only aios-contracts, got {vijnanamaya}', file=sys.stderr)
    sys.exit(1)
if manomaya != {'aios-contracts'}:
    print(f'manomaya production deps must be only aios-contracts, got {manomaya}', file=sys.stderr)
    sys.exit(1)
if contracts:
    print(f'contracts must have no production deps, got {contracts}', file=sys.stderr)
    sys.exit(1)
print('workspace crate dependency boundaries verified')
PY

forbid_crate() {
  local crate="$1"
  if ! grep -q 'forbid(unsafe_code)' "$crate/src/lib.rs"; then
    echo "$crate must forbid unsafe" >&2
    exit 1
  fi
}
pure_crates=(contracts vijnanamaya manomaya pranamaya runtime)
pure_sources=()
for crate in "${pure_crates[@]}"; do
  forbid_crate "$crate"
  pure_sources+=("$crate/src")
done

for module in core.rs capability.rs streams.rs caller.rs serial.rs time.rs vitality.rs vital_api.rs watchdog.rs wake.rs samples.rs frames.rs frames/staging.rs arch/dispatch.rs arch/dispatch/calls.rs interlock.rs process.rs; do
  if ! grep -q 'forbid(unsafe_code)' "kernel/src/$module"; then
    echo "kernel/src/$module must forbid unsafe" >&2
    exit 1
  fi
done

if grep -R -n -E 'unsafe[[:space:]]*(\{|fn|impl|trait)' "${pure_sources[@]}" --include='*.rs'; then
  echo "pure logic crates must remain free of unsafe" >&2
  exit 1
fi
python3 "$ROOT/tests/privileged_inventory.py" --self-test
echo "architecture boundary verified"
