#!/usr/bin/env python3
"""P1 active receive witness. External, independent of the earlier K5 and D5 gates."""
import argparse
import io
import json
import queue
import random
import re
import sys
import time

import progress39 as p

check = p.check
ordinary_state = p.operator_state
SEED = 39117
FIELDS = ("primary_irq", "primary_preexisting", "reserved_irq", "reserved_preexisting")


def receipt(raw, command="?"):
    if command != "$":
        return ordinary_state(raw, command)
    check(re.fullmatch(rb"P1(?: [0-9]{1,20}){5}\n", raw), f"malformed P1 receipt {raw!r}")
    result = tuple(map(int, raw.split()[1:]))
    check(0 < result[0] < 2**32 and max(result[1:]) < 2**64, "out of range P1 value")
    return result


def active_delta(before, after):
    check((before[0], after[0]) == (2, 3), "wrong P1 epochs")
    delta = {name: y - x for name, x, y in zip(FIELDS, before[1:], after[1:])}
    check(min(delta.values()) >= 0, f"active counters regressed {delta}")
    check(delta["primary_irq"] > 0 and delta["reserved_irq"] > 0,
          f"missing active UART interrupt evidence {delta}")
    return delta


def stopped(probe, op, total, epoch, sleep):
    p.settled(op.query("!"), total, 0, epoch, 1)
    first = op.query("$")
    check(first[0] == epoch, "stale P1 report after stop")
    sleep(0.95)
    d5 = op.query("@")
    # Twelve bytes including both LFs. Ordinary resume and a fresh Q are
    # discarded. Neither may be accepted now or leak across the next resume.
    probe.send("R")
    probe.challenge("Q")
    sleep(0.37)
    check(probe.lines.empty(), "ordinary response while stopped")
    p.settled(op.query(), total, 0, epoch, 1)
    later = op.query("@")
    p.wake_counts(d5, later, epoch, probe.generation, 0)
    check(later[6] == 0, "stopped wake deadline exceeded")
    check(op.query("$") == first, "active counters changed while stopped")
    p.settled(op.query(), total, 0, epoch, 1)
    check(probe.lines.empty(), "late ordinary response while stopped")
    probe.record("p1_stopped", epoch=epoch, counters=first, d5=d5, later=later)
    p.settled(op.query(f"+{epoch:08X}"), total, 0, epoch)
    return first, later


def active(probe, op, sleep=time.sleep):
    probe.start()
    probe.record("ready", boot=probe.boot, tick=probe.tick)
    op.synchronize()
    p.settled(op.query(), 0, 0)
    sleep(0.04)
    probe.request("Q")
    probe.status()
    p.settled(op.query(), 1, 0)
    before, baseline_d5 = stopped(probe, op, 1, 2, sleep)
    lanes = list("QP" * 24)
    rng = random.Random(SEED)
    rng.shuffle(lanes)
    probe.record("active_begin", seed=SEED, lanes="".join(lanes))
    for total, lane in enumerate(lanes, 2):
        # Schedule is reproducible. K5 still chooses each distinct nonce only
        # at issue. Stagger the two inputs instead of forcing a UART race.
        sleep(rng.uniform(.025, .059))
        probe.request(lane)
        sleep(rng.uniform(.019, .049))
        p.settled(op.query(), total, 0, 2)
    probe.status()
    after, final_d5 = stopped(probe, op, total, 3, sleep)
    delta = active_delta(before, after)
    check(all(y >= x for x, y in zip(baseline_d5[2:9], final_d5[2:9]))
          and final_d5[7] > baseline_d5[7], "D5 regressed or no new reports")
    probe.record("active_end", delta=delta)
    for lane in "QP":
        sleep(.04)
        probe.request(lane)
        total += 1
        p.settled(op.query(), total, 0, 3)
    probe.status()
    p.settled(op.query(), total, 0, 3)
    check(len(probe.sequences) == total == 51 and not probe.failed, "wrong admissions")
    check(probe.proc.poll() is None, "guest exited during P1 witness")
    return dict(boot=probe.boot, tick=probe.tick, generation=probe.generation, accepted=total,
                before=before, after=after, delta=delta, active_Q=24, active_P=24,
                d5_lost=final_d5[8], captured=probe.captured)


def synthetic(fault=""):
    """Use the real host parser and fresh challenge checks without a guest."""
    events = []
    lines = queue.Queue()
    args = argparse.Namespace(arch="x86_64", diagnostics=False)
    def record(event, **fields):
        events.append(event)

    class Device:
        epoch, stop, requests, p1_reads, timers, tick = 1, 0, 0, 0, 0, 20
        def poll(self):
            return None
        def settimeout(self, value):
            pass
        def sendall(self, data):
            self.command = data.decode()
        def recv(self, size):
            c = self.command
            if c == "$":
                self.p1_reads += 1
                a = int(self.epoch == 3)
                irq = a if fault != "primary" else 0
                reserved = a if fault != "reserved" else 0
                epoch = self.epoch - int(fault == "stale")
                ready = 5 - a if fault == "regressed" else 5 + a
                if fault == "stopped" and self.p1_reads == 2:
                    irq += 1
                return f"P1 {epoch} {4+irq} {ready} {2+reserved} {4+a}\n".encode()
            if c == "@":
                self.timers += 1
                loss = int(fault == "loss")
                return f"D5 {self.epoch} 1 1 {self.timers} 0 9 0 {self.requests} {loss} 1 0\n".encode()
            if c == "!":
                self.epoch += 1
                self.stop = 1
            elif c.startswith("+"):
                check(c == f"+{self.epoch:08X}", "bad fixture resume epoch")
                self.stop = 0
            else:
                check(c == "?", "bad fixture query")
            n = self.requests
            return f"{c[0]} {self.epoch} {self.stop} 1 {n} {n} 0 0 {n} 0 0 7 9\n".encode()

    class Probe(p.Progress):
        def start(self):
            self.origin = self.tick = self.proc.tick
            self.boot = 5
        def send(self, cmd):
            d = self.proc
            if d.stop:
                if fault == "leak":
                    lines.put("RESUMED")
                if fault == "ledger" and cmd.startswith("Q"):
                    d.requests += 1
                return
            d.tick += 1
            if cmd == "?":
                lines.put(f"STATUS tick={d.tick} paused=0 holders=3 caps=3 streams=0 queued=0 "
                          f"outstanding=0 credits=64 completed={d.requests} quiet=0 wakes={d.tick-20} "
                          f"gen=1 reason=ok missed=0 focus=0 origin=20 captured={d.tick-20} late=0 "
                          "max_batch=1 lost=0 clock=irq failed=0 frames=0 pinned=0")
                return
            d.requests += 1
            seq, lane, n = d.requests, cmd[0], int(cmd[1:], 16)
            if fault == "nonce" and seq == 51:
                n += 1
            result = n + (1 if lane == "Q" else 2)
            lines.put(f"REPLY lane={lane} input={n} output={result} seq={seq} decision={seq} "
                      f"gen=1 sent={2*seq} recv={2*seq+1} tick={d.tick}")

    device = Device()
    probe = Probe(device, lines, None, args, record)
    op = p.Operator(device, io.BytesIO(), record)
    op.synchronize = lambda: None
    result = active(probe, op, lambda seconds: None)
    check(events.count("challenge_verified") == 51, "fixture challenge mismatch")
    return result


def self_test():
    check(synthetic()["delta"] == dict.fromkeys(FIELDS, 1), "positive fixture error")
    for fault in ("primary", "reserved", "regressed", "stopped", "stale", "loss",
                  "nonce", "leak", "ledger"):
        try:
            synthetic(fault)
        except RuntimeError:
            continue
        raise RuntimeError(f"mutation accepted: {fault}")
    for bad in (b"P1 1 2 3 4\n", b"P1 1 2 3 4 5\n?\n", b"P1 0 1 2 3 4\n",
                b"P1 2 1 -1 1 1\n", b"P1 2 1 2 3 18446744073709551616\n"):
        try:
            receipt(bad, "$")
        except RuntimeError:
            continue
        raise RuntimeError(f"malformed P1 accepted: {bad!r}")
    print("P1 offline PASS 51 admissions, 9 negative transcripts and 5 malformed P1 responses")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--arch", choices=("aarch64", "x86_64"))
    parser.add_argument("--diagnostics", action="store_true")
    parser.add_argument("--build")
    parser.add_argument("qemu", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    # Adapt only this process. Reuse K5 capture, clock, deadlines, teardown,
    # startup and identity checks. No replacement for the original K5 gate.
    p.operator_state = receipt
    if args.self_test:
        self_test()
        return 0
    if args.qemu[:1] == ["--"]:
        args.qemu = args.qemu[1:]
    if not (args.arch and args.qemu and args.build and re.fullmatch("[0-9a-f]{12}", args.build)):
        parser.error("supply --arch, --build and -- QEMU ...")
    p.Progress.observe = active
    with (open("observed.log", "xb", buffering=0) as primary,
          open("observed.err", "xb") as errors,
          open("observed.commands.log", "x", encoding="ascii") as commands,
          open("observed.operator.log", "xb", buffering=0) as reserved,
          open("observed.progress.jsonl", "x", encoding="ascii") as events):
        def record(event, **details):
            print(json.dumps(dict(event=event, host_ns=p.now_ns(), **details)), file=events, flush=True)
        record("start", arch=args.arch, build=args.build, diagnostics=args.diagnostics,
               host_clock=p.CLOCK.implementation, resolution_ns=p.RESOLUTION_NS)
        try:
            check(p.CLOCK.monotonic and not p.CLOCK.adjustable, "unsuitable host clock")
            result = p.guest(args, record, primary, errors, commands, reserved)
        except (p.Inconclusive, OSError, RuntimeError) as exc:
            inconclusive = isinstance(exc, (p.Inconclusive, OSError))
            record("inconclusive" if inconclusive else "failed", reason=str(exc))
            print("P1 INCONCLUSIVE" if inconclusive else "P1 FAIL", str(exc), file=sys.stderr)
            return 2 if inconclusive else 1
        result.update(arch=args.arch, build=args.build, diagnostics=args.diagnostics)
        record("pass", **result)
        with open("active.json", "x", encoding="utf-8") as out:
            json.dump(result, out, indent=2)
        print("P1 PASS", json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
