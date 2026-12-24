# AIOS 3.8 · Assurance and isolation

3.7h at `f852e7d` is the reference. 3.8a separates the service internals. 3.8b addresses page ownership, delegation, dispatch and the first proof. The normal ABI remains compatible. The architecture follows the five kośas. Another kernel's benchmarks can supply comparison cases without dictating this design.

## Readings and decisions

These are engineering interpretations of the Sanskrit texts. Each decision has an owner and a test. A design can change when a test or a new platform reveals a better way to preserve the same principle.

| Text and reading | Engineering decision | Failure that must be caught |
|---|---|---|
| [Praśna Upaniṣad 3.4](https://sanskritdocuments.org/doc_upanishhat/prashna.html), *पृथक् पृथगेव सन्निधत्ते* describes the distinct assignments of the prāṇas. | L1 guards memory. L2 issues a bounded permission. The adapter in L4 handles a byte window. The registry receives only the policy and transfer interfaces. | An occupied staging slot cannot displace another holder. An ordinary serial transfer must leave a recovery sentinel intact. |
| [Bhagavad Gītā 18.30](https://heritage.iitk.ac.in/SBG/18.30), *प्रवृत्तिं च निवृत्तिं च* includes knowing when to act or refrain. | L1 refuses stale callers, unconfirmed reuse, quota exhaustion and invalid entry points. L2 may withhold permission. L3 binds approval to the exact requester and payload. | Neither a retired approval nor a stale completion can settle its replacement. A supervisor cannot issue its own recovery grant. |
| [Bhagavad Gītā 18.20](https://heritage.iitk.ac.in/SBG/18.20) concerns unity across distinct beings. | One service owns request accounting. Transports, witnesses and status reporting have separate duties. | Two identical inputs finish in reverse order. Each receipt belongs to its own decision. An unconfirmed effect remains unresolved. |
| [Bhagavad Gītā 18.14](https://heritage.iitk.ac.in/SBG/18.14) distinguishes the basis, agent, instruments and other conditions of action. | Separate the platform, actor, means, action and external conditions during failure analysis. Diagnose the actual stage before changing policy. | An ARM firmware stack probe fault during diagnostics belongs to startup. Split the diagnostic and retained service stack lifetimes. Check both release profiles on both platforms. |
| [Kaṭha Upaniṣad 1.3.3–4](https://heritage.iitk.ac.in/KTU/1.3.3) distinguishes the rider, guidance, reins and senses. | L5 expresses operator intent. Independent delivery, execution and acknowledgement have priority over elective work. | Stalling L2 and L3 must leave stop and status available. **Open until 3.8d–f.** |
| [Yoga Sūtra 1.7](https://sanskritdocuments.org/doc_yoga/yogasuutra.html) differentiates observation, inference and testimony. | Keep source review, host tests, guest observations, mathematical results and hardware measurements separate. | Reject a speed ranking based on unmatched operations, clock sources, workloads or processors. |

## Current responsibilities

- **L1 Ānandamaya** implements checked dispatch, one-time installation, revocation, frame lifetimes, quotas, staging and settlement. The boot image supplies immutable worker programs. A normal image includes only the computation entry. The diagnostic variant adds controlled test entries. The fixed ARM translation window constrains address layout. Actual page eligibility comes from the successful firmware exit map and CPU translation checks.
- **L2 Vijñānamaya** selects services and grants. Its retained lifecycle token permits admission and retirement. Startup delegates memory separately. Removing an accessor does not isolate a service in hardware. A compromised supervisor remains in the trusted domain.
- **L3 Manomaya** owns intention, one-use decisions and remembered outcomes. The runtime correlates the real IPC trace, worker generation and reply. An L3 verdict alone cannot certify delivery.
- **L4 Prāṇamaya** operates on scoped bytes. An ordinary console binding consumes one of four ordinary slots. Three remain available to other work and one additional page remains separate for recovery. Future transports must prove the same isolation under back pressure, lost completion and reset. Asynchronous DMA requires an independent quiescence guarantee.
- **L5 Annamaya** currently exposes a serial interface. STOP bypasses ordinary focus, but it still depends on the foreground service, L2 permits and the same UART. Recovery capacity alone cannot supply operator independence.

## Evidence needed to proceed

1. Reproduce the baseline, freeze replies, run the individual layers, pairs and full suite. Check the [inventory](BOUNDARIES.md) and the [K7 proof and model](../../proofs/k7/README.md). Replay stale epochs and retirement through the same Rust code on the host and both diagnostic guests.
2. Boot normal, diagnostics and peer-overrun on q35 at 256 and 512 MiB and virt at 512 and 768 MiB. The diagnostic exclusion removes one otherwise suitable page from selection. The separate diagnostic `AIOS_MAP_PROFILE=short` image limits selection to four eligible pages and must refuse before any service starts. Both tests use subsets of the real map. Neither changes physical RAM.
3. **[3.8c](3.8c.md)** introduces three independently resumable slots, elapsed-time budgets, register and SIMD state rules and a 1,000-cycle qualification per diagnostic boot. The console remains on the two one-shot workers after handoff.
4. **3.8d–f** need reserved operator input, scheduling and acknowledgement, separately restartable L2 and L3 domains, driver separation and bounded messages. Repeat with both services down, full queues and outstanding transfers. Never infer a missing device result from silence.
5. **3.8g** requires a checked Rust refinement result, failures under load, matched measurements and concurrent 30-minute trials of the exact candidate. Main remains gated. Board power, durable recovery and an independent hardware watchdog need separate hardware evidence.

## Model workloads

Treat a model as an ordinary, revocable service. L1 need not parse weights, prompts or tokens. L2 governs budget and eligibility, L3 binds an inference to its request and provenance, L4 moves its permitted tensors, and L5 presents results and cancellation. Additional inference engines should use the same message and ownership rules.

First measure the unchanged model directly, through a copy-only control and with actual L1 input and result streams. Compare every output and the labelled quality metric. Include warm-up, affinity, sample order, engine and weights. Preserve raw times and report the cost of crossing each interface. A host bridge measures its own copies and language boundary too.

Next repeat with a native, isolated model service after protected execution is qualified. For generative models, separate load time, prompt processing, first token, sustained tokens per second, p99 inter-token delay, peak memory and energy per result. Keep weights, quantization, context, input, batch size, quality criteria and physical processor matched. Repeat with cancellations, competing workloads and forced restarts. Correct attribution, healthy peer progress and operator control remain mandatory even when throughput improves.
