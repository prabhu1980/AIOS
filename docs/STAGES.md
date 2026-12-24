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
