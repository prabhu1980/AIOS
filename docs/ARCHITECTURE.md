# AIOS architecture · 3.8c engineering build

A single-core UEFI prototype for x86-64 q35 and AArch64 virt. The [qualification record](STAGES.md) describes what each test establishes. The [console procedure](TESTING_AND_QEMU.md) separates ordinary and diagnostic operation.

## How the layers work together

`boot` hands control to a retained service after `ExitBootServices`. The four layer crates each depend only on `aios-contracts` in production. `runtime` joins them. A caller cannot bypass the approval and receipt checks by reporting that work was scheduled.

| Crate | Responsibility |
| --- | --- |
| `contracts` | Common types for signals, authority, verdicts and device requests |
| `boot` | Firmware handoff, startup evidence and the foreground loop |
| `kernel` | L1 timing, rights, IPC, bounded pages, CPU mechanisms and low-level serial access |
| `vijnanamaya` | L2 admission, budgets, dispatch, recovery and console permissions |
| `manomaya` | L3 perception, attention, memory and one-use effect approvals |
| `pranamaya` | L4 P0 scoped serial transport |
| `runtime` | Retained service, transaction settlement, device registry and test fixtures |

A paired command illustrates the contract. Receive bounded input, select the evidence, obtain a scoped decision, issue two independently identified requests and verify P before Q. Every accepted request reaches its own terminal result. A declined sibling cannot consume the other's reply. Operator stop remains available outside ordinary attention.

## L1 · Ānandamaya

- **Clock and stillness.** `watchdog.rs` and `samples.rs` record actual timer IRQs. The foreground rechecks progress before HLT or WFI. A single writer stores 512 ordered counter stamps. A delayed read drains the whole available batch. Missing or overwritten evidence stops qualification. This clock cannot observe interrupts the emulator never delivered.
- **Authority and IPC.** Sealed callers use opaque IDs. Every operation checks the current slot, occupant and seal. A capability names a slot, generation and rights. Each of 12 holders has four cadence rings of 16 messages. Control records are typed and 64-byte aligned. Bulk data can be shared by stream handle. The single-core rings require exclusive access. No trace can be reused after exhaustion.
- **Pages.** A validated view of the final UEFI map and CPU translation checks supply five physical 4 KiB frames. One is reserved for recovery. While the console is bound, its dedicated staging slot leaves three ordinary pages for other work. L1 checks caller generation, the pool and the outstanding charge. Sharing excludes a writer. A pin remains charged after retirement until confirmation. The fixed execution pools are separate loader-owned pages. General allocation and DMA remain open.
- **Execution.** `arch/x86_64/tasks.rs` and `entry.S` switch to CPL3 with private CR3 mappings. `arch/aarch64/tasks.rs` and `transition.S` use EL0 and private TTBR0 mappings. Each target has three private slots with guarded stacks, exception reporting and timer preemption. [3.8c](assurance/3.8c.md) adds a resumable process ABI. Boot must reclaim all live contexts before a one-way handoff to the two original one-shot console workers. An overrun still terminates a console call. The trusted supervisor shares the privileged kernel domain. Boot packages the two immutable images. L1 accepts a single installation, bounds each entry and copies its original bytes on reset. The AArch64 privileged translation window remains a layout constraint. Both architectures also validate actual loader coverage.
- **Boot.** The active image is slot A. The test ESP reserves B with the same image. The emulated timer and watchdog share the CPU. Neither a durable rollback path nor an independent physical watchdog has been qualified.

## L2 · Vijñānamaya — intuition & discernment (Śakti)

L2 controls admission, energy, scheduling and recovery through the shared contracts. The retained supervisor receives admission and retirement authority only. L1 checks separate boot privileges before granting ordinary, staging or recovery rights. L2 still shares the privileged address space and can affect ordinary lifecycles.

| Faculty | Invariant |
| --- | --- |
| **Pramāṇa** (*Aiśvarya / Ojas*) | Bounded witnessed admission (`12`), monotonic `Kāla` heartbeats, conserved `Ojas` budgets (`[1, 64]`) with atomic `charge` + `refund` |
| **Vairāgya** | Non-clinging quarantine ledger with overflow tombstones, leak-free `Laya` dissolution, 11-beat (*Ekādaśa*) reopen check |
| **Viveka** | Discriminating balance (`Reflex > Vital > Intelligence > Background`) with anti-starvation hysteresis directly over L1 `pending_mask` |
| **Pratyakṣa** | Typed endpoint references and scoped streams. Simulated conduits are enabled for tests or the simulation feature. |
| **Niścaya** | Decisive 5-rung ascent (`Retry → Restart → QuarantineFallback → AbRollback → Śānta`), owning *Kāla* backoff and *Bīja* slot memory |
| **Pratibhā** | 5-fold *Ṛtaṁbharā* intuitive reflexes guarding *Śiva*: `Utsarga` (pressure vent/shed), `Saṁvara` (storm shutter), `Bodha` (irritant/deficit knowing), `Viśrānti` (11-beat renewal + stillness cue), `Dhṛti` (lineage digest + lingering exit witness) |

`execution.rs` keeps worker eligibility and fault records. `console_grant.rs` issues one-use, generation-bound permits. The runtime rechecks actual IPC rights before using a peer to witness recovery. Q may restart with a new generation after the replacement answers correctly. A failed probe or a missing witness leads to containment. P can be retired independently. Slot verdicts remain in memory.

## L3 · Manomaya — mind and memory

The four *Smṛti* classes currently live in RAM.

- `os-immutable` (`8 × 256 B`, sealed once)
- `user-durable` (`16 × 256 B`, `Pramāṇa`-only + checksummed `MemoryJournal`)
- `service-state` (`12 × 256 B`, generation/age-checked, purged on exit)
- `ephemeral-scratch` (`8 × 512 B`, non-persistable, zero-scrubbed on `Nidrā`/`Tamas`/exit)

It coordinates Tri-Guṇa balance (`Sattva` / `Rajas` / `Tamas`), 5 *Jñānendriyas* (`Śrotra`, `Tvak`, `Cakṣus`, `Rasanā`, `Ghrāṇa`), 5 *Karmendriyas* (`Vāk`, `Pāṇi`, `Pāda`, `Pāyu`, `Upastha`), 5 *Citta-vṛttis*, `11 + 1` *Ekāgratā* focus (with unconditional `Tvak` human override and `override_superseded` tracking), per-entity *Viparyaya* strike containment (`VIPARYAYA_STRIKE_LIMIT = 3`, cleared via `forget_entity`), *Satyam* epistemic coherence (`coherent_source`), and type-sealed `ApprovedIntent` tokens minted solely by live L2 `DiscernmentGate`. The older cycle markers belong to diagnostics.

`approval.rs` binds one pending decision per subject to evidence, the operation, generations, payload, cost and exclusive deadline. `effector.rs` rechecks the live verdict at issue. A checked global serial distinguishes two issuing engines with identical request fields. It supplies correlation only. The live console exercises word-only Vāk. Host fixtures exercise all five effectors.

## L4 · Prāṇamaya

`runtime/src/device_registry.rs` binds a client to an endpoint. It receives a narrow L2 policy view and a scoped L1 staging port. `pranamaya/src/lib.rs` accepts only a scoped byte window and a two-method serial register adapter. The boot HAL handles COM1 or PL011. Receive is limited to 16 bytes, transmit to 768. A fresh clock sample authorizes output after worker execution. No adapter receives raw IRQ, reset or bus-master authority. Serial is polled in QEMU. The full five prāṇas and supporting functions remain planned.

## L5 · Annamaya

The serial operator controls provide a limited human interface. The graphical shell, applications and networks remain planned.

## Trusted code and evidence

See the [3.7h boundary inventory](assurance/BOUNDARIES.md), [3.8 decisions and unresolved failure modes](assurance/CYCLE-3.8.md) and [K7 proof scope](../proofs/k7/README.md). The 3.7 readiness marker is retained for compatibility while these changes are qualified.

`contracts`, L2, L3, L4 and `runtime` forbid unsafe Rust at crate level. L1 forbids it in named logic modules. The kernel root denies unsafe operations in unsafe functions outside explicit unsafe blocks. Privileged code includes boot, architecture-specific Rust, standalone assembly and the two wait instructions in `stillness.rs`. Review transitions in both directions, including register restoration, exception return, page ownership and interrupt state.

The normal service rejects diagnostic commands. The diagnostics build exercises explicit fault paths and enables the simulation feature. Some seed modules remain declared in the runtime crate. Production behavior is checked through live post-handoff requests.
