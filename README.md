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

L1 carries no drivers policy, no UI, no model weights, no worldly policy, and no user records. Prāṇamaya lives in its own crate and speaks to L1 only through sealed `CallerContext` tokens and `contracts`.

## Cycle 2 — AIOS 0.2

Cycle 2 is the vital sheath. It proves the Pañca Prāṇas as engineering invariants:

1. **Prāṇa** — bounded admission, heartbeat liveness, and dispatch energy budgets.
2. **Apāna** — quarantine and L1 `Laya` dissolution with zero leaked slots or stale messages.
3. **Samāna** — cadence-balanced scheduling (`Reflex > Vital > Intelligence > Background`) with anti-starvation and hysteresis backpressure.
4. **Vyāna** — isolated serial, block, clock, entropy, and VirtIO-class transports plus capability-scoped `StreamBuffer` circulation.
5. **Udāna** — offline deterministic 5-rung recovery: retry, restart, quarantine fallback, A/B rollback verdict, and `Śānta` stillness.

The Rust toolchain is pinned in `rust-toolchain.toml`. Pure logic crates forbid `unsafe`.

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
contracts/    no_std types: entities, capabilities, signals, streams, recovery, boot slots
boot/         UEFI A/B boot stub
kernel/       Ānandamaya microkernel and HAL seams
pranamaya/    Vital supervisor, scheduler, isolated transport, 5-rung ladder
runtime/      Seed entities, storage, text console, Cycle 2 vital loop
tests/        Host, lint, boundary, toolchain, and headless QEMU runners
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
