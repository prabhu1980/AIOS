# Testing and QEMU

See [stage gates](STAGES.md) for reproducible evidence and limits.

## Host checks

```bash
./tests/host.sh    # cargo test --workspace --exclude aios-boot
./tests/lint.sh    # toolchain pin, L1 boundary, fmt, clippy
```

Run the contracts, L1, L2 decision modules, L3, L4, named pair tests and the console registry before the combined suite. L2 and L3 use test-only dependencies for integration.

## UEFI images

```bash
cargo build -p aios-boot --release --target x86_64-unknown-uefi
cargo build -p aios-boot --release --target aarch64-unknown-uefi
```

## QEMU

`x86_64`:

- machine `q35`
- OVMF firmware
- live serial checks in `tests/serial_guest.py`

`AArch64`:

- machine `virt`
- CPU `cortex-a72`
- AAVMF firmware
- live serial checks in `tests/serial_guest.py`

```bash
./tests/qemu-x86_64.sh
./tests/qemu-aarch64.sh
```

### Serial service

At `AIOS_37_READY` the host begins a new conversation with the live OS. Each command is one ASCII line. The normal boot has no seed fixtures. The trusted runtime sends the two workers their inputs by supervised IPC, enters their private x86 CPL3 or ARM EL0 contexts and checks their return values before posting replies. The timer wakes the foreground console. L4 polls a mediated UART.

| Input | Expected result |
|---|---|
| `Q0000000a` | Worker Q adds one to the unsigned 32-bit hex input. Decimal output is 11. |
| `P0000000a` | Peer P adds two. Decimal output is 12. |
| `B0000000a` | Submit Q and P before either answers. Verify P first, then Q. Each answer has its own event, decision, generation, request and return trace. |
| `!` | Immediately stop accepting work, discard the rest of this line and keep status available. |
| `?` | Show credits, completed IPC, queued and outstanding work, focus, caller and buffer counts, idle pulses, wakes, late and lost IRQ samples, failed work, frames and pins, generation and reason. Completion records the verified IPC result. Successful UART transmission is checked separately. |
| `C` | Cancel pending console focus and report the count. Already issued operations are never silently replayed. |
| `R` | Reopen intake. A busy focus returns DEFERRED. |
| `F0000000a` and `X0000000a` | Diagnostics only, after successful paired service. Admit both calls, complete P and report Q's exception as a failed request. F checks replacement by a fresh Ping and Pong. X checks isolation and retirement of a replacement that exceeds its budget. |
| `T0000000a` | On a separate diagnostic boot, overrun P, complete Q, observe retirement and verify stop and resume. |

A frame starts with its first byte and expires after 64 observed ticks or a generation change. `!` has precedence even inside a broken frame. This console operates on two fixed numeric services. It offers no command execution, physical boot selection, persistent writes or model control.

## Reproduction and qualification

```bash
./tests/check-twice.sh
AIOS_QUALIFY=1 ./tests/check-twice.sh
```

Both passes run the isolated groups, pairs, complete host tests, architecture checks and lints. The first boots the explicit diagnostics feature and verifies the earlier seed markers in addition to J4. A separate diagnostic boot per target tests peer retirement. The second pass boots the normal image and rejects diagnostic commands. In each boot the host sends fresh challenges, verifies that both send traces precede both reverse-order replies, then waits at least eight seconds and more than 660 guest ticks. A second watchdog external to the guest is provided by host timeouts.

Each status must reconcile accepted work with completed, failed and outstanding requests. It also checks that frame and pin counts return to zero. The compatibility field `missed` counts late foreground observations. The IRQ cursor checks every stamp and rejects overwrites, missing stamps and counter regression before publishing a batch. It must satisfy `tick - origin = captured = wakes + late`. The diagnostic forced delay and the ordinary service accounting start at separate boundaries.

The longer command adds concurrent 1,800-second trials on x86-64 and AArch64. Every round alternates a five-second quiet interval, four paired calls, stop, an attempted call, resume and a live request. The host checks totals, trace uniqueness, slot counts and zero outstanding work. Under GitHub Actions the same extension runs for branches named `qualification/*`. The inherited workflow job is still labelled Cycle 2. Its entry point is `tests/check-twice.sh`.

Inspect `tests/out/qemu-*.log` for guest text and `*.commands.log` for the host stimulus. The scripts print SHA-256 hashes of EFI images, disks and transcripts. The CI runner is ephemeral. Save these files locally before discarding a local test environment.

## Firmware paths

The scripts look for:

- `/usr/share/OVMF/OVMF_CODE_4M.fd` and a writable copy of `OVMF_VARS_4M.fd`
- `/usr/share/AAVMF/AAVMF_CODE.fd` and a writable copy of `AAVMF_VARS.fd`
- fallbacks under `/usr/share/ovmf` and `/usr/share/qemu-efi-aarch64`
