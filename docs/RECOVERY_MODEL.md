# Recovery model

AIOS recovers by a deterministic state machine. The same machine is used by the Cycle 1 supervisor and later by the Prāṇamaya 5-rung ladder.

## States

```
Healthy → Fault → Diagnose → Recover → Verify → Healthy
                                         ↘ Rollback
```

| State | Meaning |
| --- | --- |
| `Healthy` | Entity reports healthy and the last verify passed |
| `Fault` | A fault signal arrived on the Reflex band |
| `Diagnose` | Supervisor reads introspection and the recovery recipe |
| `Recover` | Bounded restart or recipe action |
| `Verify` | Health check after recovery |
| `Rollback` | Retry budget exhausted; restore the last known good slot |

## Rules

- Recovery is local and offline. It does not require a model or a network.
- Each recover attempt consumes one unit of `restart_budget`.
- `Verify` returns to `Healthy` only when the entity publishes `health = Healthy`.
- If `Verify` fails and budget remains, the machine returns to `Fault`.
- If `Verify` fails and budget is zero, the machine enters `Rollback`.
- `Rollback` restores slot A or slot B as named by the recipe, then stops the failed entity.

## Cycle 1 ladder (thin)

1. Detect the injected fault on `Reflex`.
2. Diagnose from the sample report.
3. Restart the sample entity once.
4. Verify restored health.
5. Print one calm status line.

The full 5-rung ladder — retry, restart, isolate, rollback, halt — is hardened in Cycle 2.

## A/B slots

Boot slot A is the active Cycle 1 image. Slot B is reserved. Rollback names a slot; Cycle 1 records the intent and keeps slot A running after a successful entity restart.
