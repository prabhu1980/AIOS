# Testing and QEMU

Cycle 2 is proven on the host and in disposable QEMU guests.

## Host checks

```bash
./tests/host.sh    # cargo test --workspace --exclude aios-boot
./tests/lint.sh    # toolchain pin, L1 boundary, fmt, clippy
```

Host tests cover contracts, the serialized ring queue, stream handles, Prāṇa admission and energy, Apāna quarantine leaks, Samāna cadence balance, Vyāna isolated circulation, the Udāna 5-rung ladder under fault injection, A/B rollback verdicts, and the Cycle 2 seed loop.

## UEFI images

```bash
cargo build -p aios-boot --release --target x86_64-unknown-uefi
cargo build -p aios-boot --release --target aarch64-unknown-uefi
```

## QEMU

`x86_64`:

- machine `q35`
- OVMF firmware
- serial log checked for the Cycle 2 vital loop

`AArch64`:

- machine `virt`
- CPU `cortex-a72`
- AAVMF firmware
- serial log checked for the same vital loop

```bash
./tests/qemu-x86_64.sh
./tests/qemu-aarch64.sh
```

Each script builds the image, boots headless, waits for `AIOS_CYCLE2_COMPLETE`, asserts the required serial markers in order, and rejects panic, seed-loop failure, Prāṇamaya failure, or `watchdog disable failed` text.

## Required serial markers

- `boot slot A`
- `boot slot contract: A active, B reserved`
- `AIOS 0.2 Pranamaya vital sheath`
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
- `AIOS status: sample entity healthy after bounded restart`
- `prana: admission bounded`
- `prana: heartbeat live`
- `prana: energy budget enforced`
- `samana: cadence balance ok`
- `vyana: isolated circulation ok`
- `apana: quarantine clean`
- `udana: fault injected`
- `udana: rung 1 retry`
- `udana: rung 2 restart`
- `udana: rung 3 quarantine fallback`
- `udana: rung 4 ab rollback verdict`
- `udana: rung 5 santa`
- `pranamaya: health verified`
- `AIOS status: pranamaya vital sheath healthy`
- `stillness: enter`
- `AIOS_CYCLE2_COMPLETE`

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
