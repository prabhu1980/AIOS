# AIOS vision

AIOS is a from-scratch operating system written in Rust. It is built inside-out, following the Pañca Kośa: five sheaths from the still core to the outer world.

The purpose of Cycle 1 is a first breath. The machine boots, the core stays quiet, a sample entity lives, fails, and is restored, and the operator sees one calm status line. Later cycles add vitality, memory, discernment, and worldly interface without thickening the core.

## Design stance

- Write every layer from a blank sheet. No Linux kernel, no POSIX base, no borrowed OS personality.
- Keep engineering language in English. Sanskrit names mark layer boundaries and design intent.
- Put isolation, A/B slots, verification, and rollback in the reliability model of the OS.
- Prefer stillness over polling. At rest the core sleeps. Work arrives as signals on cadence rings.
- Give intelligence a womb of flow from day one: control stays small and typed; bulk data moves by capability-scoped shared buffers.

## What AIOS is for

AIOS is a local-first system that can observe itself, heal itself, and remain usable offline. Human override stays at the outer layer. The core only connects isolated entities in time.

## What Cycle 1 proves

A developer can build the workspace, boot QEMU on `x86_64` and `AArch64`, and watch the seed loop complete: boot, IPC, introspection, persistence, fault, recovery, stillness.
