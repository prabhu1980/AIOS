# Testing and QEMU

See [stage gates](STAGES.md) for reproducible evidence and limits.

## Host checks

```bash
./tests/host.sh    # cargo test --workspace --exclude aios-boot
./tests/lint.sh    # toolchain pin, L1 boundary, fmt, clippy
```

Run the contracts, L1, L2 decision modules, L3 and named pair tests before the combined suite. L2 and L3 use test-only dependencies for integration.

## UEFI images

```bash
cargo build -p aios-boot --release --target x86_64-unknown-uefi
cargo build -p aios-boot --release --target aarch64-unknown-uefi
```

## QEMU

`x86_64`:

- machine `q35`
- OVMF firmware
- ordered serial checks in `tests/qemu-common.sh`

`AArch64`:

- machine `virt`
- CPU `cortex-a72`
- AAVMF firmware
- ordered serial checks in `tests/qemu-common.sh`

```bash
./tests/qemu-x86_64.sh
./tests/qemu-aarch64.sh
```

The checks cover the seed, L2 and L3 demonstrations followed by firmware exit and eleven live timer beats. Earlier markers describe the individual demonstrations. They do not establish that services remain available afterward.

## Determinism

```bash
./tests/check-twice.sh
```

This runs host tests, lints, and both QEMU boots twice. Both passes must succeed with the same markers. Run logs are preserved as `tests/out/qemu-*-run1.log` and `tests/out/qemu-*-run2.log`.

## Firmware paths

The scripts look for:

- `/usr/share/OVMF/OVMF_CODE_4M.fd` and a writable copy of `OVMF_VARS_4M.fd`
- `/usr/share/AAVMF/AAVMF_CODE.fd` and a writable copy of `AAVMF_VARS.fd`
- fallbacks under `/usr/share/ovmf` and `/usr/share/qemu-efi-aarch64`
