# K7 v1 proof build

AIOS Cycle 3.8b, isolated assurance tooling. Read [the transition specification](SPEC-v1.md) before [the Lean model and proofs](K7.lean). No worktree or Cargo build is needed.

## Reproduce

From the repository root in PowerShell 7 on Windows x86-64, run

```powershell
pwsh -NoProfile -File proofs/k7/check.ps1 -Mutants
python proofs/k7/explore.py
```

On a fresh machine append `-Bootstrap`. This downloads and checks the [official Lean 4.22.0 Windows release](https://github.com/leanprover/lean4/releases/tag/v4.22.0) and extracts the compiler and Init library in a temporary tools directory (override with `-ToolDir`) with Windows bsdtar and zstd support. The archive is 395,150,727 bytes. The SHA-256 digest recorded by the [release API](https://api.github.com/repos/leanprover/lean4/releases/tags/v4.22.0) is `b57d0a5295a6653818ef6e71f0bf1107c8b6575739b18b68460bf61025d52137`. No global installation or administrator rights are needed.

The offline path checks the executable digest, release and commit. The core proof command is `lean -j 1 -DwarningAsError=true K7.lean`. It imports only Init. The wrapper checks the printed dependencies of all nine public results against Lean's standard logical axioms `propext`, `Classical.choice` and `Quot.sound`. The two optional negative runs alter one rule at a time on standard input and must falsify a concrete witness. A compilation error alone does not qualify.

## Results

Checked with Lean 4.22.0 commit `ba2cbbf09d4978f416e0ebd1fceeebc2c4138c05` using both the normal command and `-Bootstrap -Mutants`. The checked source SHA-256 was `af2dc16c156243359c9743e6731d9f3fc38bda1c63815e6f81f551d9f406ced5`.

| Result | Established for this model |
| --- | --- |
| `invariant` | Initialization and each step preserve live owners, previously issued pins within the serial high-water mark and conservation in both pools. Counting follows directly from the representation for every state. |
| `generationSafe`, `noRetiredOwner` | After successful revocation the old caller is permanently noncurrent. No page of any reachable successor state can retain or regain that owner. |
| `releaseRetires`, `revokeRetires`, `oldHandle` | An owned handle retires at release or revocation and cannot confer ownership in any successor. |
| `pinnedUntilSettlement` | Every trace excluding that ticket's confirmation preserves both the pin and the frame generation. The page cannot become free. |
| `duplicateSettlement`, `confirmedRetirement` | Settling a retiring pin frees the frame. A duplicate confirmation is a state-preserving operation even after other events. |

The executable trace admits Q1, allocates and pins A, revokes Q1, admits Q2, waits, and attempts premature reuse. It then confirms the old transfer, attempts allocation by stale Q1, allocates and pins for Q2 and redelivers Q1's old ticket. The three snapshots passed. Both injected faults, reuse of the revoked epoch and removal of the unconfirmed pin, caused the trace checks to fail as expected.

These are inductive abstract safety results for arbitrary finite trace length in the small instance. The [Rust trace](../../runtime/src/qualification.rs) checks selected observations on the host and with guest physical page backing. Rust refinement and hardware evidence remain open.

## Independent finite exploration

The standalone Python transcription checks the normalized Lean file digest, enumerates the v1 state transitions, verifies the witness and seeks shortest failures under two changes to the rules. All 44,017 reachable states are expanded. The deepest shortest path has 18 steps. The remaining frontier is empty. The 91 labels per state include denials and idle. There are 4,005,547 transitions and 270,500 state changes. These counts apply to the Python transcription. Comparing the witnesses and counts does not prove the transcription equivalent to Lean.
