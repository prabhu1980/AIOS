#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# L1 Ānandamaya must stay policy-free, driver-free, and app-name-free.
if grep -R -n -E 'pranamaya|Virtio|scheduler|supervisor|Annamaya|sample entity' kernel/src --include='*.rs'; then
  echo "kernel contains outer-sheath policy or driver names" >&2
  exit 1
fi
if grep -R -n -E 'unsafe[[:space:]]*(\{|fn|impl|trait)' contracts/src --include='*.rs'; then
  echo "contracts must remain free of unsafe" >&2
  exit 1
fi
if grep -R -n -E 'unsafe[[:space:]]*(\{|fn|impl|trait)' pranamaya/src --include='*.rs'; then
  echo "pranamaya must remain free of unsafe" >&2
  exit 1
fi
if ! grep -q 'forbid(unsafe_code)' contracts/src/lib.rs; then
  echo "contracts must forbid unsafe" >&2
  exit 1
fi
if ! grep -q 'forbid(unsafe_code)' pranamaya/src/lib.rs; then
  echo "pranamaya must forbid unsafe" >&2
  exit 1
fi
echo "architecture boundary verified"
