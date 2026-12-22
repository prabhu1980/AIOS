# Recovery model

AIOS recovers by a deterministic state machine. Cycle 2 hardens that machine into the Udāna 5-rung ladder. Recovery is local, offline, and free of model inference.

## Cycle 1 states

```
Healthy → Fault → Diagnose → Recover → Verify → Healthy
                                         ↘ Rollback
```

The Cycle 1 supervisor still uses this thin machine for the sample entity restart.

## Udāna 5-rung ladder

| Rung | Name | Action |
| --- | --- | --- |
| 1 | Retry | Bounded transient retry with deterministic backoff ticks `1, 2, 4, …` |
| 2 | Restart | L1 `Laya` revocation, fresh admission, and new capability minting |
| 3 | Quarantine fallback | Isolate the failed entity and serve a deterministic degraded path |
| 4 | A/B rollback | Record slot health, emit a verdict, and arm rollback on the boot slot contract |
| 5 | Śānta | Enter safe stillness when retry, restart, fallback, and both boot slots are exhausted |

## Rules

- Recovery does not require a model or a network.
- Each rung consumes a bounded budget. Exhausted budgets climb; they do not spin.
- Rung 2 must leave zero leaked capability, stream, holder, or mailbox slots.
- Rung 4 names slot A or slot B. Cycle 2 records the verdict and trigger. Firmware chain-load of slot B remains a boot-stub concern.
- Rung 5 stops recovery. The core then enters hardware stillness.

## A/B slots

Boot slot A is the active Cycle 2 image. Slot B is reserved at `EFI/AIOS/BOOTB.EFI`. The boot slot contract stores health for each slot and a rollback-armed flag. An unhealthy active slot with a healthy peer yields `Rollback(B)`. Two unhealthy slots yield `Exhausted` and climb to Śānta.
