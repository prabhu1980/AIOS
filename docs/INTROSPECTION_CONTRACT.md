# Introspection contract

Every live entity can publish one `IntrospectionReport`. Vijñānamaya treats that report as system truth for the entity.

## Report fields

| Field | Meaning |
| --- | --- |
| `entity` | Stable `EntityId` |
| `purpose` | Short English statement of why the entity exists |
| `state` | Current life state: `Starting`, `Running`, `Degraded`, `Faulted`, `Recovering`, `Stopped` |
| `dependencies` | Entity ids this entity needs |
| `health` | `Healthy`, `Suspect`, `Failed` |
| `recovery_recipe` | Bounded recipe the supervisor may apply |
| `flow` | Latest cadence snapshot observed by the entity |

## Recovery recipe

A recipe names:

- `restart_budget` — maximum bounded restarts
- `rollback_slot` — A/B slot to restore if the budget is spent
- `verify_after_recover` — health must be checked before returning to `Healthy`

## Flow snapshot

Every signal and every report can carry:

| Field | Meaning |
| --- | --- |
| `cadence_band` | `Reflex`, `Vital`, `Intelligence`, or `Background` |
| `trace_id` | Correlates one flow across rings and streams |
| `source_entity` | Publisher of the signal |
| `backpressure` | `Clear`, `Rising`, or `Saturated` |
| `ring_depth` | Occupancy of the observed band |

Control stays on rings. Bulk bytes stay in `StreamBuffer` objects named by `SignalHandle`. Introspection observes metadata and health. It does not copy stream payloads.

## Cycle 1 sample

The sample entity publishes:

- purpose: `cycle1-sample`
- state: `Running` when healthy, `Faulted` after injection
- recovery recipe: restart budget 2, verify after recover
- flow: last Vital heartbeat metadata

The supervisor reads that report after restart and accepts only `Healthy`.
