# Testing and QEMU

Cycle 1 is proven on the host and in disposable QEMU guests.

## Host checks

```bash
./tests/host.sh    # cargo test --workspace --exclude aios-boot
./tests/lint.sh    # cargo fmt --check && cargo clippy -- -D warnings
```

Host tests cover contracts, the Cycle 1 serialized `&mut self` ring queue, stream handles, recovery transitions, high-volume IPC, revocation and generation-bumped slot reuse, and the seed loop against a fake platform. Multi-core lock-free concurrency arrives in later cycles.

## UEFI images

```bash
cargo build -p aios-boot --release --target x86_64-unknown-uefi
cargo build -p aios-boot --release --target aarch64-unknown-uefi
```

## QEMU

`x86_64`:

- machine `q35`
- OVMF firmware
- serial log checked for the seed loop

`AArch64`:

- machine `virt`
- CPU `cortex-a72`
- AAVMF firmware
- serial log checked for the same seed loop

```bash
./tests/qemu-x86_64.sh
./tests/qemu-aarch64.sh
```

Each script builds the image, boots headless, waits for `AIOS_CYCLE1_COMPLETE`, asserts the required serial markers in order, and rejects panic, seed-loop failure, or `watchdog disable failed` text.

Cycle 1 QEMU proves the seed loop on a serialized kernel queue. The user-durable seed record is persisted by the runtime store. Completion is printed only after the final UEFI watchdog disable succeeds. The guest does not yet prove hardware address-space isolation, disk-backed durability, or multi-core concurrency.

## Required serial markers

- `AIOS 0.1 Anandamaya core`
- `stillness: armed`
- `cadence rings: reflex vital intelligence background`
- `IPC round-trip ok`
- `stream buffer zero-copy ok`
- `introspection published`
- `user record persisted`
- `fault injected`
- `supervisor detected fault`
- `recovery restart`
- `health verified`
- `AIOS status: sample entity healthy after bounded restart`
- `stillness: enter`
- `AIOS_CYCLE1_COMPLETE`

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
