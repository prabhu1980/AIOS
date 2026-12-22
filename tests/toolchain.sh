#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ ! -f rust-toolchain.toml ]]; then
  echo "missing rust-toolchain.toml" >&2
  exit 1
fi
if ! grep -q 'channel = "1.83.0"' rust-toolchain.toml; then
  echo "toolchain is not pinned to 1.83.0" >&2
  exit 1
fi
if [[ ! -f Cargo.lock ]]; then
  echo "missing Cargo.lock" >&2
  exit 1
fi

version="$(rustc --version)"
if [[ "$version" != rustc\ 1.83.0* ]]; then
  echo "unexpected rustc: $version" >&2
  exit 1
fi
echo "toolchain pin verified: $version"
