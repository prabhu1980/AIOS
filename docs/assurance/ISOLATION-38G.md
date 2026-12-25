# 3.8g qualification boundary

The target is a single-core UEFI service on QEMU q35 x86-64 and virt AArch64. This document defines a candidate. Evidence is keyed to the full Git revision and EFI SHA-256 outside the build. A later edit requires fresh evidence.

## Architecture and responsibility

| Owner | Implemented responsibility | Remaining trusted operation |
|---|---|---|
| L1 Ānandamaya | Page bounds, saved state, dispatch, slot budgets, queues, epoch, permit and receipt accounting | Hardware access, timer, trap entry and exit, reclamation and capability validation |
| L2 Vijñānamaya | Slot 4 authorizes initial holders, selects eligible lanes, heartbeat mask and recovery probe or containment | Credit and heartbeat bookkeeping, existing recovery ladder, rights and witness checks |
| L3 Manomaya | Slot 5 owns focus, evidence, one-use grants, two spent lanes and bounded episodes | Scope transport, original issuer checks, independent L1 settlement and reply validation |
| L4 Prāṇamaya | Slot 7 governs serial requests, read continuation, stopping, transmit validation and completion | Bounded register access, staging and the last consumed identity for replacement |
| Ordinary service | Slot 6 owns frame parsing, age, worker generation, pause and command decoding. Slots 0 and 1 run numeric workers. | A privileged single-CPU bridge moves bounded words, enforces scope, invokes workers and formats results |
| Operator | Slot 2 decodes the second UART. Slot 3 makes the fixed recovery decision. | Boot polls first, can latch stop directly, drains stale ordinary bytes and enacts replacement. |
| L5 Annamaya | Emulated UART and page-backed endpoints | No physical power, persistence, accelerator or hardware performance claim |

The roles follow [Praśna Upaniṣad 3.4](https://sanskritdocuments.org/doc_upanishhat/prashna.html) by analogy. A distinct duty retains its own state. [Bhagavad Gītā 18.30](https://heritage.iitk.ac.in/SBG/18.30) suggests separating the power to withhold an action from the obligation to account for a past action. [Yoga Sūtra 1.7 and 1.11](https://sanskritdocuments.org/doc_yoga/yogasudhAkaraH.html) guide the distinction between observations, inference, testimony and retained evidence. The acceptance checks supply the engineering evidence.

## Fixed service ABI

At startup the K3 demonstration bank must be reclaimed before the eight service slots are installed. Each of slots 4 through 7 runs an independently compiled and reviewed page. Versioned scalar words are the only request and reply values. A 512-byte private state window persists across successful invocations. An exception or timer cutoff leaves the slot unavailable. Replacement under a stopped, current epoch scrubs its memory, increases generation and reinitializes only the affected service. The private L3 attempt counter uses 25 bits and must refuse exhaustion. One paired request can require 39 L3 entries. The general host engines are distinct reference implementations.

L1 grants each ordinary service slot two calibrated IRQ intervals per five-interval fixed window. Elapsed counter charges span the user invocation and intervening traps. Credits stay with the slot on replacement. Rounding up permits less than one interval of quantization plus interrupt latency and dispatch overhead. A fixed window can allow a burst across its boundary. The independent control path runs before ordinary service on a timer wake. Do not infer hardware deadlines or a sliding-window bound.

### Service budget at a period boundary

The dispatch countdown uses the positive remaining credit rounded up to one or two IRQs. Zero credit denies entry. Clipping the countdown again at a fixed period end used to allow an immediately arriving IRQ to take a fully funded service offline. When the two rules differ, at most one interval remains in the old period and more than one interval of credit is available. The old credit can cover that suffix. On return L1 charges total elapsed time once and debits the portion after rollover against the current period. Replacement preserves the budget. A genuine cutoff still isolates the service and no command is automatically reissued.

The phase test controls interrupt arrival in a host fixture. The operator channel observed ordinary isolation during a timed-out x86 run, but the event's exact slot and cause were not recorded. A fresh complete qualification is required for the changed L1.

## Acceptance and failure replay

1. Compare the firmware with the four independently reviewed user pages per target. Review compiler, ABI, page hashes, control flow and the privileged inventory. Run host components, pair fixtures, the chain, full regression, lint and both memory profiles. Require all four shortage refusals.
2. On the reserved UART use `?` for status, `!` to stop, `R` for recovery, `K` for diagnostic confirmation and `+` for resume. The last three need the current eight-digit hexadecimal epoch. Check stale commands, withheld scheduling, pending vs quiescent, retained pins and wrong receipts. A pre-request firmware transcript is separate from protocol data.
3. On diagnostic images only, raw `~` saturates the active resources. Raw `j k l` individually terminate, suspend or overrun L2. Raw `m n o p` interrupt L3 before grant, after grant, after issue and before settling a returned result. Raw `q r s t` repeat with L2 unavailable. Raw `u v` interrupt framing and serial operation separately. Send one byte without a newline for each case. A replacement must reject the prior key before resuming. Equal inputs 40 have distinct Q and P results of 41 and 42 and distinct traces.
4. Repeat the abstract K7 model, rejection fixtures and Rust witnesses. Check an exact source-level transition against its specification. Record each excluded assumption. One refinement does not establish full implementation correctness.
5. Run concurrent 1,800-second mixed trials on both targets. Record serial commands, quiet progress, wake and interrupt accounting, and outstanding work. Keep timed comparisons separate from builds and long trials. Compare the same workload with 3.7h, and follow up the ARM paired-request tail seen between 3.8e and 3.8f. Report uncertainty and the observed tails.

A matched receipt establishes software accounting. Confirmation of an external device effect, persistent recovery across loss of power, independent physical control and a verified compiler remain outside this qualification.
