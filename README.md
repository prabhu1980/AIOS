# AIOS

Experimental Rust operating system with a policy-free kernel, a supervisor and a coordinating mind. Cycle 3.7 is a single-core UEFI prototype for two QEMU machines. Two short-lived user contexts run under a trusted supervisor.

Made by Purpledrops from heaven.

AIOS grows **inside-out** through five Pañca Kośa layers. The core stays still, minimal, and policy-free. Intelligence, memory, vitality, and worldly interface live outward from that core.

## Architecture

| Layer | Kośa | Role |
| --- | --- | --- |
| L1 | **Ānandamaya** | Ultra-minimal `no_std` microkernel and UEFI A/B boot stub (*Śiva / Hiraṇyagarbha*). Non-aliasing `u64` capability handles, sealed caller identity, isolated `12×4×16` cadence rings, zero-copy `stream_with_mut`, monotonic time, and true idle stillness (`HLT` / `WFI`). |
| L2 | **Vijñānamaya** | Intuition & discernment sheath (*Śakti / Buddhi* over pure `Ojas` energy): `Pramāṇa`, `Vairāgya`, `Viveka`, `Pratyakṣa`, `Niścaya` 5-rung recovery, 5-fold `Pratibhā` reflexes, and fail-closed `DiscernmentGate`. Implemented in `vijnanamaya/`. |
| L3 | **Manomaya** | Coordinating mind and memory: Tri-Guṇa governor, 5 *Jñānendriyas* & 5 *Karmendriyas*, 5 *Citta-vṛttis*, `11+1` *Ekāgratā* focus table, type-sealed `ApprovedIntent`, four in-memory *Smṛti* classes, and checksummed `MemoryJournal`. Implemented in `manomaya/`. |
| L4 | **Prāṇamaya** | P0 serial transport over scoped, polled UART access in QEMU. L2 budgets each direction. L1 retains the hardware access and frame pool. |
| L5 | **Annamaya** | Outer world: human shell, compositor, daily apps, opt-in networks, direct human override. Planned for Cycle 5. |

L1 carries no UI, model weights or user records. L1–L4 each depend only on `aios-contracts` in production. The architecture HAL and UEFI entry use low-level unsafe operations. The kernel logic modules, contracts, L2, L3, L4 and runtime forbid unsafe code.

See [engineering evidence](docs/STAGES.md) for active gates. Memory and slot verdicts are in RAM. The two EFI paths currently contain the same image.

## Cycle 2 & Cycle 3 — AIOS 0.2 / 0.3

- **L2 `Vijñānamaya` (Cycle 2 baseline over pure `Ojas` energy):**
  1. **Pramāṇa** — bounded admission (`12`), monotonic `Kāla` heartbeats, and conserved `Ojas` budgets (`[1, 64]`).
  2. **Vairāgya** — quarantine tombstones, `Laya` dissolution, and `Ekādaśa` (`11`-beat) reopen checks.
  3. **Viveka** — cadence-balanced scheduling (`Reflex > Vital > Intelligence > Background`) over L1 `pending_mask`.
  4. **Pratyakṣa** — capability-scoped isolated conduits and zero-copy `stream_with_mut`.
  5. **Niścaya** — offline 5-rung ascent with per-entity *Kāla* backoff and *Bīja* A/B slot verdicts.
  6. **Pratibhā** — 5-fold intuitive guards (`Utsarga`, `Saṁvara`, `Bodha`, `Viśrānti`, `Dhṛti`) plus `DiscernmentGate`.
- **L3 `Manomaya` (Cycle 3 functional layer):**
  - Tri-Guṇa balance (`Sattva` / `Rajas` / `Tamas`), 5 *Jñānendriyas* (`Śrotra`, `Tvak`, `Cakṣus`, `Rasanā`, `Ghrāṇa`), 5 *Karmendriyas* (`Vāk`, `Pāṇi`, `Pāda`, `Pāyu`, `Upastha`), 5 *Citta-vṛttis*, `11+1` *Ekāgratā* focus with unconditional `Tvak` human override, type-sealed `ApprovedIntent`, and 4-class zero-scrub *Smṛti* store with checksummed `MemoryJournal`.

The Rust toolchain is pinned in `rust-toolchain.toml`. Pure logic crates forbid `unsafe`.

## PDCA roadmap

| Cycle | Version | Focus |
| --- | --- | --- |
| 1 | 0.1 | Ānandamaya core and first breath |
| 2 | 0.2 | Vijñānamaya intuition & discernment over pure `Ojas` energy |
| 3 | 0.3 | Manomaya Tri-Guṇa mind, 5+5 Indriyas, focus governor, 4-class *Smṛti* |
| 3.5 | 0.3.5 | Bare-metal grounding (`ExitBootServices`, IDT/PIC/PIT, `VBAR_EL1`/GICv2/CNTV, watchdog, live `KalaClock` & `stillness::run_cycle`) + *Viparyaya* containment & *Satyam* coherence |
| 3.5R | 0.3.5-r.1 | Reproduce nine gaps and separate component, pair and integrated tests |
| 3.6 | 0.3.6 | Retained supervisor and mind, live console, matched IPC receipts, elapsed budgets and recovery probes |
| 3.7 | 0.3.7 | Protected workers, interrupt accounting, bounded frame ownership, one-use effect approvals and the first L4 serial port |
| 4 | 0.4 | VirtIO/NVMe drivers, disk-backed *Smṛti*, attestation, SMP, self-coding |
| 5 | 0.5 | Annamaya shell, compositor, daily apps |

## Repository layout

```
docs/         Vision, architecture, introspection, recovery, QEMU testing
contracts/    no_std types: entities, capabilities, signals, streams, vijnana, manas
boot/         UEFI A/B boot stub, ExitBootServices, live stillness::run_cycle
kernel/       L1 Ānandamaya microkernel, HAL interrupts/timers, watchdog, stillness
vijnanamaya/  L2 Buddhi intuition, discernment, supervision, and 5-rung ascent
manomaya/     L3 Tri-Guṇa mind, 5+5 Indriyas, focus table, 4-class Smṛti & effector
pranamaya/    L4 P0 bounded serial adapter
runtime/      Seed entities, HardwareKalaClock, storage, console, live Cycle 2 & 3 loops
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

The normal boot accepts fresh serial requests after firmware exit. `./tests/check-twice.sh` runs separate diagnostic and normal guests on both targets. `AIOS_QUALIFY=1 ./tests/check-twice.sh` adds two simultaneous 30-minute normal-boot trials. See [test semantics and commands](docs/TESTING_AND_QEMU.md).

## Specs

- [Vision](docs/VISION.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Introspection contract](docs/INTROSPECTION_CONTRACT.md)
- [Recovery model](docs/RECOVERY_MODEL.md)
- [Testing and QEMU](docs/TESTING_AND_QEMU.md)

---

Made by Purpledrops from heaven.
