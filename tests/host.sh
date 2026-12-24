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
unit contracts -p aios-contracts --lib
unit L1 -p aios-kernel --lib
unit L2 -p aios-vijnanamaya --lib -- pramana:: viveka:: pratibha:: bija:: niscaya::
unit L3 -p aios-manomaya --lib -- --skip full_l1_l2_l3_union
unit pairs -p aios-runtime --test layer_pairs
echo "=== L1 + L2 + L3 and full regression ==="
cargo test --workspace --exclude aios-boot --offline --frozen
echo "=== 3.5R reproduction only. All nine known failures must be observed ==="
if cargo test --workspace --exclude aios-boot --offline --frozen --no-fail-fast -- --ignored >"$report" 2>&1; then
  echo "Re-evaluate the baseline. No failures surfaced." >&2
  exit 1
fi
grep -E '^test .* \.\.\. FAILED$' "$report"
test "$(grep -cE '^test .* \.\.\. FAILED$' "$report")" = 9
test "$(grep -cE '^thread .*panicked at' "$report")" = 9
