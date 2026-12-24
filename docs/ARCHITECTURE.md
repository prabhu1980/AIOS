# AIOS architecture

AIOS is organized inside-out. Each outer layer may depend inward. The core never depends outward.

## L1 · Ānandamaya — core

Ānandamaya is the bliss sheath: near-nonexistent, ultra-minimal, policy-free.

The Cycle 1 core provides only:

- UEFI boot on an A/B slot stub
- Serial console for bring-up
- Exception and panic containment
- Monotonic time
- Sealed caller identity minted by the kernel
- Capability handles
- Zero-copy capability IPC
- Cadence signal rings
- Stream buffers for bulk flow
- Entity, capability, and stream revocation with generation-bumped slot reclamation
- True idle stillness

Cycle 1 proves a serialized `&mut self` ring queue, in-process capability-checked seed entities, and real `HLT` / `WFI` stillness. L1 holds zero user or application records; the Cycle 1 seed record lives in the runtime outer-sheath store. The kernel admits opaque `EntityId` values through its admission table. Hardware address-space isolation, disk-backed durable store, and multi-core lock-free concurrency arrive in later cycles.

The kernel contains no device policy, no UI, no model weights, no application logic, and no user records.

### Stillness and waves

The core is rhythmic. Work is not discovered by ad-hoc polling or lock contention.

At rest, Ānandamaya drops to zero frequency:

- `x86_64`: `HLT`
- `AArch64`: `WFI`

A wake source is an interrupt, a timer tick, or a signal posted to a cadence ring. After the Cycle 1 seed loop finishes, the boot stub disables the UEFI watchdog, fails boot if that disablement fails, prints `AIOS_CYCLE1_COMPLETE`, and enters this idle sleep.

### Cadence bands

IPC and I/O signaling use typed cadence **signal rings** in four bands. Cycle 1 runs these rings as a serialized `&mut self` queue. Multi-core lock-free concurrency arrives in later cycles.

| Band | Use |
| --- | --- |
| `Reflex` | Hardware interrupts, faults, immediate containment |
| `Vital` | Health checks, supervision heartbeats, recovery |
| `Intelligence` | High-throughput reasoning and context flow |
| `Background` | Deferred, non-urgent work |

The kernel drains bands in that order. A full ring raises backpressure instead of spinning.

### The womb of intelligence — Garbha

Ānandamaya stays free of LLM weights and worldly policy. Its I/O and memory primitives are still shaped for intelligence and its flow.

Two paths stay separate:

1. **Control signals.** Small `Signal` messages travel on cadence rings. Every signal carries `cadence_band`, `trace_id`, `source_entity`, and `backpressure`.
2. **Bulk flow.** Sensory I/O, VirtIO buffers, and future tensor streams travel in capability-scoped `StreamBuffer` regions. A `SignalHandle` names the buffer. The bytes are not copied through the ring.

Vijñānamaya can later observe this live flow without scraping unstructured logs.

### Capability IPC

Cycle 1 uses an explicit in-process trust boundary: the boot/runtime harness mints `CallerContext` tokens through `&mut Kernel` via `Kernel::admit`. Hardware privilege separation arrives in later cycles. An entity then speaks only through that kernel-minted `CallerContext` and handles it holds. A handle names a slot, a generation, and rights. The kernel checks the sealed caller and the handle before it moves a signal or maps a stream. Zero-copy means the owner grants the receiver a read handle on the same `StreamBuffer`. The receiver reads under its own authority. The bytes are not copied through the ring.

Admission is name-agnostic: L1 records opaque `EntityId` values in a fixed holder table. `Kernel::revoke_entity`, `Kernel::revoke_capability`, and `Kernel::release_stream` reclaim slots and bump generations so repeated restart cycles cannot exhaust the fixed tables, and stale handles from a previous generation stay rejected after reuse.

### Address spaces

Each entity has an address-space identity in the Cycle 1 contract. Cycle 1 gates stream mapping by capability inside one boot image. Hardware page-table isolation is a later HAL step. HAL seams exist for `x86_64` QEMU `q35` + OVMF and `AArch64` QEMU `virt` + AAVMF / `cortex-a72`.

### Boot

The boot stub is a UEFI application. Slot A is the default Cycle 1 image at `EFI/BOOT/BOOTX64.EFI` or `EFI/BOOT/BOOTAA64.EFI`. Slot B is reserved at `EFI/AIOS/BOOTB.EFI` for later A/B rollback. The stub initializes serial output, disables the UEFI watchdog or fails boot, runs the seed loop, disables the watchdog again, prints completion, and enters stillness.

## L2 · Vijñānamaya — intuition & discernment (Śakti)

Vijñānamaya is the second implemented sheath directly around Ānandamaya (`vijnanamaya` crate). It preserves the pure `Ojas` energy mechanics while structuring every faculty around classical Sanskrit *Buddhi* / *Pratibhā* intuition:

| Faculty | Invariant |
| --- | --- |
| **Pramāṇa** (*Aiśvarya / Ojas*) | Bounded witnessed admission (`12`), monotonic `Kāla` heartbeats, conserved `Ojas` budgets (`[1, 64]`) with atomic `charge` + `refund` |
| **Vairāgya** | Non-clinging quarantine ledger with overflow tombstones, leak-free `Laya` dissolution, 11-beat (*Ekādaśa*) reopen check |
| **Viveka** | Discriminating balance (`Reflex > Vital > Intelligence > Background`) with anti-starvation hysteresis directly over L1 `pending_mask` |
| **Pratyakṣa** | Direct capability-scoped perceptual conduits (serial, block, clock, entropy, VirtIO seam) plus `StreamBuffer` circulation |
| **Niścaya** | Decisive 5-rung ascent (`Retry → Restart → QuarantineFallback → AbRollback → Śānta`), owning *Kāla* backoff and *Bīja* slot memory |
| **Pratibhā** | 5-fold *Ṛtaṁbharā* intuitive reflexes guarding *Śiva*: `Utsarga` (pressure vent/shed), `Saṁvara` (storm shutter), `Bodha` (irritant/deficit knowing), `Viśrānti` (11-beat renewal + stillness cue), `Dhṛti` (lineage digest + lingering exit witness) |

It calls L1 only through sealed `CallerContext` and boot-minted `VitalityAuthority` tokens.

## L3 · Manomaya — mind and memory

Manomaya lives in the standalone `manomaya` crate (`#![no_std]`, `#![forbid(unsafe_code)]`, deps = `{aios-contracts}` only). It holds four durable *Smṛti* state classes:

- `os-immutable` (`8 × 256 B`, sealed once)
- `user-durable` (`16 × 256 B`, `Pramāṇa`-only + checksummed `MemoryJournal`)
- `service-state` (`12 × 256 B`, generation/age-checked, purged on exit)
- `ephemeral-scratch` (`8 × 512 B`, non-persistable, zero-scrubbed on `Nidrā`/`Tamas`/exit)

It coordinates Tri-Guṇa balance (`Sattva` / `Rajas` / `Tamas`), 5 *Jñānendriyas* (`Śrotra`, `Tvak`, `Cakṣus`, `Rasanā`, `Ghrāṇa`), 5 *Karmendriyas* (`Vāk`, `Pāṇi`, `Pāda`, `Pāyu`, `Upastha`), 5 *Citta-vṛttis*, `11 + 1` *Ekāgratā* focus (with unconditional `Tvak` human override), and type-sealed `ApprovedIntent` tokens minted solely by live L2 `DiscernmentGate`. Cycle 3 runs live in both `x86_64` and `AArch64` QEMU boots (`AIOS_CYCLE3_COMPLETE`).

## L4 · Prāṇamaya — vital currents

The pure energy (`Ojas`) and rhythm mechanics live in Vijñānamaya's core seam today while outer vitality / driver expansion matures alongside Cycle 3.5–5.

## L5 · Annamaya — outer world

Annamaya is the human and device surface. Cycle 1–3 use a serial text console only. Compositor, apps, and networks mature in Cycle 5.

## Crate map

| Crate | Layer | Responsibility |
| --- | --- | --- |
| `contracts` | All | Shared `no_std` types (`vijnana`, `manas`, capabilities, rings, streams) |
| `boot` | L1 | UEFI entry and A/B stub (`AIOS_CYCLE2_COMPLETE`, `AIOS_CYCLE3_COMPLETE`) |
| `kernel` | L1 | HAL, stillness, capabilities, rings, streams, revocation |
| `vijnanamaya` | L2 | *Buddhi* intuition, `DiscernmentGate`, supervision over pure `Ojas` energy |
| `manomaya` | L3 | Tri-Guṇa mind, 5+5 Indriyas, focus table, 4-class *Smṛti*, effector dispatcher |
| `runtime` | L2/L3/L5 seed | Sample entity, storage, console text, live Cycle 2 & Cycle 3 loops |

## Unsafe policy

`unsafe` lives in HAL seams: port I/O, MMIO, interrupt tables, and UEFI table walks. Each block carries a `// SAFETY:` comment. Pure logic crates `contracts`, kernel logic modules, `vijnanamaya`, `manomaya`, and `runtime` use `#![forbid(unsafe_code)]`.
