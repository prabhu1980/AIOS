# AIOS 3.8g engineering package · L1 rollover correction

[Download the archive](AIOS-38g-build.zip) and verify [SHA256SUMS](SHA256SUMS). The build input is `5e11378d4d04f850f0d241ec182a9a925989fdb6`. The Git bundle in the ZIP points to that input. This packaging commit adds the release files only. Four UEFI images, the private page manifest, the allocator proof and its Lean output are included. The embedded SHA256.txt covers the other 13 entries.

## What changed

A call with sufficient remaining credit can now run across a fixed period boundary. The two-interval allowance per five intervals, actual elapsed charge and exhausted-slot refusal stay in place. The earlier x86 timeouts revealed ordinary service isolation on the second run. The records cannot identify the exact historical cause. [Qualification boundary and assumptions](../../docs/assurance/ISOLATION-38G.md)

## Local results

The host suite passed 281 tests. Sixteen guest profiles produced 12 successful boots and four expected shortage refusals. The two concurrent normal guests shared 1,800.078 seconds of mixed workload. x86-64 completed 3,174 replies and AArch64 completed 3,156. Neither reported an outstanding request at the final check or lost IRQ samples. x86-64 reported 109 late samples and AArch64 10.

Against 3.7h, the paired median change in mean host time was +1.37% for raw mailbox work and −5.28% for supervised work over 130 matched pairs each. Paired-request serial P99 rose 12.92% on x86-64 and 12.14% on AArch64 across four boot pairs each. The serial path needs further investigation. These results describe specific host and QEMU workloads. No board, model inference, cross-OS rank or whole-kernel proof is claimed.
