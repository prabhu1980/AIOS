#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
"$ROOT/tests/toolchain.sh"
unit() {
  local label="$1"
  shift
  echo "=== $label ==="
  cargo test --offline --frozen "$@" | tee "$report"
  grep -Eq '^test result: ok\. [1-9]' "$report"
}
report="$(mktemp)"
trap 'rm -f "$report"' EXIT
echo "=== External K5 and P1 observer controls (synthetic) ==="
python3 -B tests/progress39.py --self-test
python3 -B tests/active39.py --self-test
unit contracts -p aios-contracts --lib
unit L1 -p aios-kernel --lib
unit L2 -p aios-vijnanamaya --lib -- pramana:: viveka:: pratibha:: bija:: niscaya:: execution:: console_grant:: domain:: d5::
unit L3 -p aios-manomaya --lib -- --skip full_l1_l2_l3_union
unit L4 -p aios-pranamaya --lib
unit L5 -p aios-boot --bin aios-boot
unit goal39 -p aios-runtime --test goal39
unit pairs -p aios-runtime --test layer_pairs
unit console -p aios-runtime --lib -- device_registry::
unit ownership -p aios-runtime --lib -- qualification::
unit protocol -p aios-runtime --test continuity_protocol
echo "=== L1 + L2 + L3 + L4 and full regression ==="
cargo test --workspace --exclude aios-boot --offline --frozen
echo "=== All 3.5R regressions must run in the normal suite ==="
if git grep -En '#\[ignore([^a-z_]|$)' -- '*/src/*.rs' '*/tests/*.rs'; then
  echo "A layer test is disabled" >&2
  exit 1
fi
