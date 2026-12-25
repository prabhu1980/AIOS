# Cycle 3.9 · Recovery and stillness

Engineering branch based directly on the 3.8g release at `5d5d6639`. The paused
3.8h performance variant and its endurance trials are outside this branch.

## What must stay awake

[Praśna 4.1–3](https://sanskritdocuments.org/doc_upanishhat/prashna.html)
asks which faculties continue when others rest. “प्राणाग्नय एवैतस्मिन् पुरे जाग्रति”
describes the vital fires. Our engineering analogy is that a stopped service must
leave a way for its operator to check and resume it.

[Sāṅkhyakārikā 29–31](https://sanskritdocuments.org/doc_z_misc_major_works/IshvarakRiShNasAnkyakArikA.html)
describes the coordinated work of distinct faculties, “स्वां स्वां प्रतिपद्यन्ते”.
Apply this distinction to who can report a wake, grant a turn and confirm an
effect. A receipt available to one participant cannot prove a later participant
finished. These passages guide design. Only the checks below can test it.

## Responsibility and limits

| Owner | Implementation | Remaining work |
|---|---|---|
| L1 Ānandamaya | Preserve the 100 Hz periodic timer while active. Mask, arm and check both serial inputs before waiting. In a settled stop only, allow a bounded one-shot. Record elapsed counter units independently of actual IRQ samples. | Arbitrary due-work scheduling, deterministic boundary injections on target, independent reset clock and cause. |
| L2 Vijñānamaya | One-use per-clock console authority. Eight-entry D5 metadata queue. Sequence gaps and loss survive drains. Label the clock domain of a known deadline. | Continuous independent supervision through stalls, including total timer loss. A pure classification test alone cannot prove independent detection. |
| L3 Manomaya | Bounded native Rust goals bind the skill, request, source incarnation, effect scope and attempt. Unknown outcomes wait for the original readback. A goal cannot approve itself. | The two traces use host fixtures. The existing protected mind still handles guest console decisions. Learned inference is deferred under R4. |
| L4 Prāṇamaya | Count distinct active IRQs and other observed readiness separately. Leave data for the authorized receive. Track incomplete lines. Record local transfer separately from worker settlement. | Full asynchronous transmit completion, wider device coverage and hardware trials. |
| L5 Annamaya | A separate operator path takes precedence over ordinary execution. Read-only stopped queries expose counters and one recovery incident. | Full human interface, durable records and operator studies. |

An early control poll does not mint an ordinary turn or pet the watchdog.
An ambiguous dual-port wake counts as readiness. No IRQ credit is assigned to
either port. A normal byte can remain in the hardware FIFO until the next L2
grant. Keep the periodic fallback for active service, pending output, partial
commands, pressure and uncertain readiness. A late stopped window prevents
further coalescing in this boot. Timer-driven watchdog coverage depends on
timer progress.

## Operator observations

The ordinary channel receives none of these queries. Send one byte on the
reserved UART during a stop. Use a complete newline-terminated reply.

| Query | Wire fields in order |
|---|---|
| `@` | D5 epoch stopped serial_wakes timer_wakes already_ready elapsed_raw late reports lost generation replacements |
| `#` | K5 epoch failed_trace failed_generation verified_generation retries |
| `$` | P1 epoch primary_irq primary_other_ready reserved_irq reserved_other_ready |

A zero verified generation means the replacement has yet to pass its own probe.
The old request remains failed even after that probe. Output accepted locally
does not establish remote receipt. Verify a new challenge after resuming.

## Reproduction

Run `bash tests/host.sh` and `bash tests/lint.sh` with the pinned Rust toolchain.
The two Python self-tests exercise the observers with synthetic data.
After the original serial gates, use separate fresh working directories per
probe and boot. Supply the same isolated QEMU machine, code, private vars and
ESP arguments as the serial tests. The probes add both UARTs, display and
monitor options. Replace the shell variables with absolute paths. Use
`--diagnostics` on diagnostic images only.

```bash
python3 -B "$root/tests/progress39.py" --arch "$arch" --log observed.log --build "$id" --wake39 -- "$qemu" "${machine[@]}"
python3 -B "$root/tests/active39.py" --arch "$arch" --build "$id" -- "$qemu" "${machine[@]}"
```

Require a fresh replacement reply, progress of the healthy peer, unchanged
failed-request accounting, actual wake evidence on both ports, no observer
loss and no ordinary effects during stop. Retain every adverse result. Compare
3.8g with the exact release candidate under matched load, including tail
latency. Keep the original control, isolation, RAM, proof and 1,800-second
dual-target checks. Emulated timing and IRQ counts cannot establish board
power or a physical latency advantage. No release follows from this document.
