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
