# Engineering gates

## 3.5R · Reproduction

Pinned sources on [GitHub](https://github.com/prabhu1980/AIOS) are L1 `638ecb1a`, L2 `51dd380a` and the integrated base `0c59c0ef40f9cf17b5c02bc924585554e7b29fe6`. Compare behaviour to the integrated base. Historical main `28b34605` contains no OS. The [fresh run](https://github.com/prabhu1980/AIOS/actions/runs/51525103612) passed 127 host tests twice and reported eleven IRQ beats after exit on x86-64 and AArch64 QEMU. A separate local Rust 1.83 build passed 127/127 on Windows.

Reproduction changes no service behaviour. The version, test labels and historical sheath names were inconsistent. The current sources place supervision in L2. Rust enforces the unsafe boundary in pure logic. HAL and boot require separate review. Neither a timer marker nor the RAM journal proves continuous service or cold persistence.

| Gate | Added observations |
|---|---|
| L1 | All 768 queue positions, 128 release cycles and transition between quiet and active. |
| L2 | Four failures. Eight-credit stall, heartbeat sampling race, immediate retry despite a future deadline and a healthy active slot falling through to terminal stillness. |
| L3 | Two failures. Equal-priority starvation and a rejected seventeenth key consuming journal space. |
| Pairs | J1 real send and refund, J2 isolated stream reuse with a test adapter, J3 perception and decision with a real gate. |
| L1–L3 | Three failures. A peer, an older identical job or even no dispatch could result in an incorrect acknowledgement. |

At the reproduction revision, run `tests/check-twice.sh` on Ubuntu with the pinned toolchain and CI packages. Check the 135 passing controls separately from the nine known failures. The runner explicitly executes the ignored cases and counts the failed assertions. A green reproduction job records the defects. For 3.6, all nine must become passing normal tests. Changes to a test fixture must preserve the failing condition.

Distinguish each decision, action and receipt while retaining one request history. This engineering reading of Bhagavad Gītā 18.20 and 18.30 and Praśna Upaniṣad 3.4 is tested by interleaving requests and isolating one failed worker. No doctrinal interpretation substitutes for measured behaviour.

## 3.6 · Retained service

The [3.5R gate](https://github.com/prabhu1980/AIOS/actions/runs/51526133178) reproduced the nine failures on both passes. The [first joint trial](https://github.com/prabhu1980/AIOS/actions/runs/51527280217) answered new requests after exit, including after 802 x86-64 and 794 ARM timer ticks in the idle test. The post-trial audit added the controls below. Qualify the exact final revision again before promotion.

| Owner | Repair and audit | Acceptance evidence |
|---|---|---|
| L1 and boot | Separate demo data, validated aligned map summary, OS timer, nonblocking UART input, bounded transmit that reports failure. | Both targets answer unpredictable input after exit. Check the final map and counter deltas. Test partial TX failure. |
| L2 | Sample time once. Renew credits on elapsed eleven-tick boundaries. Bound dispatch, isolate recipient rotation and cancellation. Give each recovery its own deadlines. | 10,000 unit jobs for each allowance 1, 8, 11, 64. Test IPC-only progress, rejected-send refund, elapsed retries, fresh generation, probe timeout and all 18 slot cases. |
| L3 | Bind observed evidence to the current decision. Age ordinary focus, keep operator precedence and preflight both journal and table capacity. | Test FIFO refill, supersession, explicit cancellation, replay prefix, expiry and stale caller retirement. |
| Integrated | Match route trace and word. Associate both L1 traces with a particular decision and live destination. Defer on occupied focus. | Reverse two real requests. Reject switched identical requests, stale fragments and expired replies. Require a peer response strictly between observed worker expiry and recovery. |

### Decision record

- **Attribution.** A successful scheduling cycle could acknowledge a different request. Applying the discrimination in Bhagavad Gītā 18.30, a scheduling choice alone cannot authorize a completion. Match the owned work, then separately verify the reply where one is expected. Preserve other work on cancellation.
- **Continuity.** Praśna Upaniṣad 3.4 describes a distribution of functions. Keep scheduling and recovery in L2, evidence and intent in L3 and transport in L1. Bhagavad Gītā 18.20 informs the shared history. A single retained service connects them through hardware time, identities and receipts.
- **Control.** The chariot distinction in Kaṭha Upaniṣad 1.3.3–6 informed the separation of attention, decision and action. An explicit stop bypasses ordinary deliberation, incomplete input is discarded and resumption requires another frame. Test once with all eleven ordinary focus slots occupied.

These mappings are design interpretations. Release decisions depend on executable observations. The prototype reports queue delay and elapsed IRQ progress. Preemptive task isolation, independent hardware watchdogs, per-task CPU time, physical power consumption, persistent data, distinct bootable rollback images and board qualification remain open. The next stage must preserve this test set.

## 3.7 · Protection and accountability

Compare to integrated 3.6 at `575a96ef`. The engineering changes preserve separate responsibility and a shared trail of observations. Gītā 18.30 informs the distinction among a proposal, permission, execution and verified completion. Gītā 18.20 and Praśna Upaniṣad 3.4 inform the common request history across distinct roles. Kaṭha Upaniṣad 1.3.3–6 informs the separate operator stop path.

| Step | Change | Evidence to require |
| --- | --- | --- |
| Interrupts | A 512-entry single-writer log stores each delivered IRQ sequence and sampled counter. A guarded idle transition checks the last observation. | Reproduce eight isolated delays, force a batch of at least nine actual interrupts on both guests, reject overflow and never fabricate extra work. |
| K4 | Four ordinary aligned pages and a recovery page. Readers share, writers need exclusivity. Pinned pages stay unavailable for reuse until the transfer settles. | Exhaust, retire, refuse stale transfers, scrub, reuse, then check frame and pin counts. |
| K3 | Two fixed address spaces with guarded stacks, exception return and timer preemption. L2 selects eligible dispatches. A trusted runtime mediates calls and replies. | Verify peer isolation, exception code and location, independent peer service, recovery with a new generation, failed probe retirement and the other lane overrunning. |
| D6 | One pending approval per subject with immutable evidence, operation, cost, target generation, payload and deadline. | Check all five effectors against changed verdicts on the host. Exercise word-only Vāk on the live guest. A refusal cannot count as accepted work or abandon its sibling. |
| L4 P0 | The emulated COM1 or PL011 endpoint receives one bounded read and write window per clock sample through a scoped register interface. | Test grants after readmission, partial transfer cleanup, a fresh transmit sample after preemption, and normal operation through the serial registry. |
| Joint audit | Recheck the witness's actual IPC rights before starting recovery. | With no eligible witness, contain the failure and retain operator control. Count every admitted request exactly once, including exceptions. |

Qualification requires both CPU targets, a clean build, all 3.5R and 3.6 controls, a matched host IPC comparison and extended mixed trials. See [the test procedure](TESTING_AND_QEMU.md). The local comparison uses a 5% guard on the median paired change in raw IPC time including p99 batch means. The host measures the IPC path only.

### Boundaries of the evidence

- User computations are fixed, one-shot calls. Preemption ends the call. The supervisor is protected from the workers and remains privileged alongside the kernel. General resumable processes and a separately isolated supervisor process remain open.
- The page pools are reserved in the image. They do not manage all physical RAM. Pinned-transfer settlement models a quiesced device. The live serial port is polled, with no DMA or bus mastering. L4 runs as trusted safe Rust with a narrow interface. Further driver isolation and the rest of Prāṇamaya remain open.
- Deadlines use sampled ticks. The dispatch budget measures delivered interrupts. A transmit grant is timed at issue. Neither this grant nor a UART write proves end-to-end delivery to a physical user. The original eight delays can only be located within 3.6 status intervals.
- Q has a bounded restart path. P can be retired independently while Q continues. A general restart policy, persistent storage, SMP, physical timing, independent watchdog hardware and boot rollback remain outside this stage.

## 3.8a and 3.8b · Engineering qualification

[Current decisions and gates](assurance/CYCLE-3.8.md) supersede the historical descriptions of the console reserve, worker programs and firmware map. [K7](../proofs/k7/README.md) covers a small ownership model. The normal host suite replays the ownership witness. Both diagnostic boots repeat it on the selected physical backing. Use a separate diagnostics-only image built with `AIOS_MAP_PROFILE=short` to exercise early refusal. No 3.8 promotion follows from a partial cycle.

## 3.8c · Resumable execution

[The process contract and qualification procedure](assurance/3.8c.md) cover three private slots, retirement, calibrated CPU budgets and handoff. The two live console services still use their original ABI. The 3.8d operator reserve and the L2 and L3 migrations remain separate stages.

## 3.9 · Recovery and stillness under R4

See the [engineering scope and checks](assurance/RECOVERY-39.md). The baseline is 3.8g. Promotion remains conditional on the original gates and measured improvement.
