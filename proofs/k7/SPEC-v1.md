# K7 frame retirement model v1

**Scope.** Cycle 3.8b, first abstract invariant only. The safety questions are whether a revoked incarnation or a released frame handle can acquire ownership again, and whether any unconfirmed ticket can lose its frame. The model projects the ownership metadata of a single kernel lifetime. No stop, user request, CPU or scheduling guarantee is claimed.

## State and starting point

- Two identities Q and P. Each has a current incarnation number and an admitted bit. Start unadmitted at number 1. Admit at most incarnations 1 and 2. The final revocation leaves an unadmitted sentinel 3.
- Two ordinary slots A and B and one reserve R. Slot identity determines the pool forever. Each slot has a generation, optional owner (identity and incarnation), and optional transfer serial. Start at zero with neither owner nor serial.
- One global last-issued serial starts at zero. Each new pin takes its checked successor. Cap frame generations and transfer serials at two in this first instance. This exposes generation reuse attempts and a second transfer on the same generation. Natural numbers model checked arithmetic. Larger-than-limit requests can be denied without changing state.
- A handle identifies a slot and its precise generation. A ticket identifies a slot, generation and serial. Pins overlap ownership. A slot is free iff it has neither owner nor serial, owned iff it has an owner, and retiring iff it has no owner but retains its serial.

## Atomic transitions

Each call commits at a single boundary. Invalid guards leave state unchanged. The reserve permission bit is supplied by a trusted delegator. Its issuance lies outside this projection.

| Event | Guard | Commit |
| --- | --- | --- |
| Admit | Inactive identity, incarnation within limit | Mark admitted. |
| Revoke | Exact currently admitted caller | Inactivate and advance its incarnation, clear every matching owner, keep every pin unchanged. |
| Allocate | Current caller, free slot, generation below limit, reserve permission if slot R | Advance frame generation and install caller as owner. Slot selection is an input. |
| Release | Current caller owns this exact frame generation | Clear owner, keep pin unchanged. |
| Pin | Current caller owns this exact generation, no active transfer, serial available | Advance serial, install it as the slot's only active pin. |
| Settle | Matching slot, generation and active serial, with trusted confirmation of endpoint quiescence | Remove that pin. The frame is free only if ownership has ended. |
| Denial, waiting, unconfirmed timeout or other invisible operation | Always | No change. |

Simultaneous events are serialized. Settle before release leaves ownership intact until release. Release or revoke before settle leaves a retiring frame. A cancel before issue, a failed transfer and a partial result can end the pin only through confirmed settlement. A stale or duplicate confirmation cannot settle a later transfer.

Revocation before an owner operation denies that operation. If a stop boundary is present in an enclosing system, that system closes ordinary admission first on a tie and then orders only permitted events, including independent settlement. This projection does not implement or prove the stop gate. An absent clock, missing input or indefinite delay may produce arbitrarily many unchanged steps. These safety claims impose no deadline and assume no eventual confirmation.

## Obligations and correspondence

Induct over finite traces from initialization. Owners must remain live. Retired caller generations stay retired. Retired handles cannot regain ownership. Count every slot exactly once in its original pool, with pinned slots a subset of occupied slots. A pin must remain active until its own confirmed settlement. An old settled serial must not release another pin.

The reference is AIOS `f852e7d9306e22519733a6f06a0514ee4316abcf`. Its `kernel/src/frames.rs` blob `2cb166adeaae13b779f9d45e2193ee95a7432375` also occurs at the 3.8a refactor `c43046acf4dc0901c89e2d5b5383ef1fc603f23d`. Proposed K4 scoped allocation tokens and quota enforcement are outside v1. The abstract reserve guard assumes a trusted prior authority check.

| Projection | Rust counterpart and remaining assumptions |
| --- | --- |
| Admit and revoke | `kernel/src/core.rs` admission, liveness and revocation. A successful readmission projects to retire then admit with no intervening external operation. The abstraction counts distinct per-actor incarnations instead of concrete global caller seals. |
| Allocate, release, revoke | `Pool::allocate`, `Kernel::owned`, `Pool::retire_slot`, `Pool::retire`. Rust has four ordinary pages plus one reserve, first-free selection and 64-bit checked bounds. The model uses a smaller population. |
| Pin | `Kernel::pin`. Pin starts at reservation, before `claim`. Length, direction, reader and byte operations are outside the projection. A rejected pin is a stutter. |
| Settle | `Kernel::settle`. The trusted transport must confirm quiescence. Ticket metadata other than its lifetime-unique serial and frame is omitted. No bus master, bytes or data scrubbing are modeled. |
| Occupancy | `Kernel::frames_in_use` counts owner or active. `Kernel::pinned` counts active, including retirement. |

The proof is about this transition system only. It supplies no Rust refinement theorem, full-state exploration result, assembly or translation-cache argument, boot-map or machine proof, hardware assessment, or proof of policy, spatial isolation or progress. The first milestone leaves those gates open.

## Rust trace in 3.8b

[The same witness](../../runtime/src/qualification.rs) holds three other ordinary pages and a recovery sentinel in fixed use. This makes the selected ordinary page the only eligible candidate. The trace checks refusal of early reuse, stale authority, the charge while pinned, zeroed replacement bytes, rejection of a duplicate settlement, preservation of the reserve and final counts. The diagnostic boot must emit the complete marker after this test, before exposing a console. [L1 tests](../../kernel/src/frames.rs) separately exercise repeated grants, cross-instance handles, the last representable seal, and restricted supervisor authority.

The boot image contains more than one kernel instance during diagnostics. Within one loaded image, a checked issuance counter supplies distinct caller and lifecycle seals. It is a correlation mechanism, supplies no randomness and makes no assertion about persistence across boots. The scope of the Lean model is still one instance.
