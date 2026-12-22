# AIOS

AI-native, self-healing operating system built from scratch in Rust.

Made by Purpledrops from heaven.

AIOS grows **inside-out** through five Pañca Kośa layers. The core stays still, minimal, and policy-free. Intelligence, memory, vitality, and worldly interface live outward from that core.

## Architecture

| Layer | Kośa | Role |
| --- | --- | --- |
| L1 | **Ānandamaya** | Ultra-minimal `no_std` microkernel and UEFI A/B boot stub. Capability handles, sealed caller identity, zero-copy capability IPC, cadence signal rings, monotonic time, and true idle stillness (`HLT` / `WFI`). |
| L2 | **Vijñānamaya** | Discerning intellect: system truth, live introspection, tamper-evident audit, local-first diagnostics. Hardened in Cycle 4. |
| L3 | **Manomaya** | Coordinating mind and memory: four durable state classes, structured local memory, intent coordination, stillness/focus governor. Hardened in Cycle 3. |
| L4 | **Prāṇamaya** | Vital engine: entity supervisor, scheduler, isolated drivers, deterministic 5-rung self-healing ladder that works offline. Hardened in Cycle 2. |
| L5 | **Annamaya** | Outer world: human shell, compositor, daily apps, opt-in networks, direct human override. Matured in Cycle 5. |

L1 carries no drivers policy, no UI, no model weights, no worldly policy, and no user records. It does provide the I/O and memory primitives intelligence needs: a Cycle 1 serialized `&mut self` cadence ring queue for control signals, capability-scoped `StreamBuffer` handles for bulk zero-copy flow, and generation-bumped revocation so fixed kernel slots can be reused. Multi-core lock-free concurrency arrives in later cycles.

## Cycle 1 — AIOS 0.1

Cycle 1 is the first breath. It proves:

1. Silent boot of the Ānandamaya core.
2. Capability IPC on serialized `&mut self` cadence queues, including a live QEMU check.
3. A sample entity publishes an `IntrospectionReport` and writes a RAM-only seed record in the runtime store, outside L1.
4. In-process, capability-checked seed entities, controlled fault injection, bounded restart, and one calm serial status report.
5. Real `HLT` / `WFI` stillness after the firmware watchdog disable succeeds; boot fails if that disablement fails.

Cycles 2–5 add hardware address-space isolation, disk-backed durable store, and multi-core lock-free concurrency.

## PDCA roadmap

| Cycle | Version | Focus |
| --- | --- | --- |
| 1 | 0.1 | Ānandamaya core and first breath |
| 2 | 0.2 | Prāṇamaya supervisor, drivers, 5-rung self-healing |
| 3 | 0.3 | Manomaya durable state and focus governor |
| 4 | 0.4 | Vijñānamaya introspection, audit, disposable-QEMU self-coding |
| 5 | 0.5 | Annamaya shell, compositor, daily apps |

## Repository layout

```
docs/         Vision, architecture, introspection, recovery, QEMU testing
contracts/    no_std types: entities, capabilities, signals, streams, recovery
boot/         UEFI A/B boot stub
kernel/       Ānandamaya microkernel and HAL seams
runtime/      Cycle 1 seed entities, supervisor, storage, text console
tests/        Host, lint, and headless QEMU runners
```

## Quickstart

Requirements: Rust 1.83 with `x86_64-unknown-uefi` and `aarch64-unknown-uefi`, QEMU, OVMF, AAVMF, `mtools`, and `dosfstools`.

```bash
rustup target add x86_64-unknown-uefi aarch64-unknown-uefi
./tests/host.sh
./tests/lint.sh
./tests/qemu-x86_64.sh
./tests/qemu-aarch64.sh
./tests/check-twice.sh
```

`./tests/check-twice.sh` runs the full host suite, lints, and both QEMU boots twice back-to-back.

## Specs

- [Vision](docs/VISION.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Introspection contract](docs/INTROSPECTION_CONTRACT.md)
- [Recovery model](docs/RECOVERY_MODEL.md)
- [Testing and QEMU](docs/TESTING_AND_QEMU.md)

---

Made by Purpledrops from heaven.
