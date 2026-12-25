#!/usr/bin/env python3
"""K5 external progress witness. Run with the serial_guest.py QEMU prefix.

Use a fresh --log path each time. The two UARTs belong to one emulated guest.
Only the host clock and observer run outside it. No reset, recovery command or
automatic retransmission is performed when progress is unknown.
"""
import argparse
import contextlib
import io
import json
import math
from pathlib import Path
import queue
import re
import secrets
import socket
import subprocess
import sys
import threading
import time

import serial_guest as wire

check = wire.check
now_ns = time.perf_counter_ns
SECOND = 1_000_000_000
CLOCK = time.get_clock_info("perf_counter")
RESOLUTION_NS = max(1, math.ceil(CLOCK.resolution * SECOND))


def duration(ns):
    """Keep the raw difference but never turn identical samples into zero latency."""
    check(ns >= 0, "host performance counter regressed")
    return dict(raw_ns=ns, elapsed_ns=ns if ns >= RESOLUTION_NS else None,
                below_resolution=ns < RESOLUTION_NS)


class Inconclusive(RuntimeError):
    """The host cannot establish progress across the observation gap."""


class PrimaryDeadline(Inconclusive):
    pass


def operator_state(raw, command='?'):
    """One reserved receipt. No primary request data or clock assumptions."""
    check(re.fullmatch(re.escape(command[0].encode("ascii")) + rb"(?: [0-9]+){12}\n", raw), f"invalid control receipt {raw!r}")
    state = tuple(map(int, raw.split()[1:-2]))
    epoch, stopped, ready, accepted, done, failed, pending, issued, held, pressure = state
    check(epoch and max(stopped, ready, pressure) <= 1, "invalid operator state")
    check(accepted == done + failed + pending and done <= issued <= accepted
          and held <= pending, "unreconciled operator receipt")
    if command == "!":
        check(max(map(int, raw.split()[-2:])) <= 50_000, "late stop latch or notification")
    return state


def settled(state, accepted, failed, epoch=1, stopped=0):
    check(state == (epoch, stopped, 1, accepted, accepted - failed, failed, 0, accepted, 0, 0),
          f"operator ledger differs from verified primary replies: {state}")


class Operator:
    def __init__(self, peer, raw, record):
        self.peer, self.raw, self.record = peer, raw, record

    def synchronize(self):
        # EDK2 can echo console setup and diagnostics to the second UART.
        # Quarantine bytes preceding our first request. Never accept them as evidence.
        self.peer.settimeout(0.05)
        data = bytearray()
        while True:
            try:
                part = self.peer.recv(4096)
            except socket.timeout:
                break
            check(part, "control EOF before observation")
            self.raw.write(part)
            data.extend(part)
            check(len(data) <= 65536, "excess control preamble")
        check(not re.search(rb"[?+!RKX](?: [0-9]+){12}\r?\n", data),
              "unsolicited receipt before first query")
        self.record("control_preamble", count=len(data))

    def query(self, command="?"):
        self.record("control_tx", command=command)
        start = now_ns()
        self.peer.settimeout(1)
        data = bytearray()
        try:
            self.peer.sendall(command.encode("ascii"))
            while not data.endswith(b"\n"):
                left = SECOND - (now_ns() - start)
                if left <= 0:
                    raise Inconclusive("control deadline")
                self.peer.settimeout(left / SECOND)
                part = self.peer.recv(256)
                if not part:
                    raise Inconclusive("control EOF")
                self.raw.write(part)
                data.extend(part)
                check(len(data) <= 256, "excess control reply")
        except OSError as exc:
            raise Inconclusive(f"control transport: {exc}") from exc
        elapsed = now_ns() - start
        if elapsed > SECOND:
            raise Inconclusive("control deadline")
        if command == "#":
            check(re.fullmatch(rb"K5(?: [0-9]+){5}\n", data), f"invalid K5 status {data!r}")
            state = tuple(map(int, data.split()[1:]))
        elif command == "@":
            check(re.fullmatch(rb"D5(?: [0-9]+){11}\n", data), f"invalid D5 response {data!r}")
            state = tuple(map(int, data.split()[1:]))
        else:
            state = operator_state(bytes(data), command)
        self.record("control_rx", state=state, **duration(elapsed))
        return state


def wake_counts(first, second, epoch, generation, recoveries):
    for sample in (first, second):
        check(sample[:2] == (epoch, 1), "D5 lost stop or epoch")
        check(sample[8] == 0 and sample[9:] == (generation, recoveries),
              "lost report or wrong replacement state")
    check(all(b >= a for a, b in zip(first, second)), "D5 counters regressed")
    check(second[2] > 0 and second[3] > first[3] and second[7] > 0,
          "no independent serial, timer or report evidence")


class Progress(wire.Probe):
    """Reuse the released startup, fresh nonce, receipt and IRQ checks unchanged."""

    def __init__(self, proc, lines, commands, args, record):
        super().__init__(proc, lines, commands, args)
        self.record = record
        self.recovered = None
        self.fault_trace = 0
        self.peer = None
        self.expired = None
        self.renewed = None

    def send(self, command):
        self.record("primary_tx", command=command)
        try:
            super().send(command)
        except OSError as exc:
            raise Inconclusive(f"primary transport: {exc}") from exc
        self.record("primary_flushed", command=command)

    def read(self, timeout=5):
        try:
            line = self.lines.get(timeout=max(timeout, 0))
        except queue.Empty:
            raise PrimaryDeadline("primary response deadline") from None
        if line is None:
            raise Inconclusive(f"primary EOF, QEMU exit={self.proc.poll()}")
        check(not wire.FAILURE.search(line), f"guest fault: {line}")
        if self.tick:
            self.record("primary_rx", line=line)
        if self.tick and (failure := wire.FAILED.fullmatch(line)) and failure[1] == "Q":
            self.fault_trace = int(failure[6])
        if self.tick and (match := re.fullmatch(r"EXPIRED tick=(\d+)", line)):
            self.expired = int(match[1])
        if self.tick and (match := re.fullmatch(r"RECOVERED gen=2 tick=(\d+)", line)):
            self.recovered = int(match[1])
        return line

    def request(self, lane):
        # The inherited fault protocol sends P only after EXPIRED and generates
        # the first replacement Q nonce only after a validated RECOVERED notice.
        peer = self.expired is not None and self.recovered is None and lane == "P"
        fresh = self.recovered is not None and self.renewed is None and lane == "Q"
        before = self.tick
        start = now_ns()
        super().request(lane)
        elapsed = now_ns() - start
        check(self.tick > before, "challenge did not advance the guest")
        if peer:
            check(self.tick > self.expired, "missing progress during replacement")
            self.peer = self.tick
        if fresh:
            check(self.generation == 2 and self.peer is not None
                  and self.peer < self.recovered < self.tick, "unverified replacement")
            self.renewed = self.tick
        self.record("challenge_verified", lane=lane, guest_tick=self.tick,
                    while_expired=peer, after_replacement=fresh, **duration(elapsed))

    def observe(self, operator):
        self.start()
        self.record("ready", boot=self.boot, tick=self.tick)
        operator.synchronize()
        settled(operator.query(), 0, 0)
        self.request("B")
        self.status()
        settled(operator.query(), 2, 0)
        self.record("quiet_window_start", tick=self.tick)
        self.idle_probe()
        self.record("quiet_window_challenged", wire_monotonic_s=self.idle_seconds,
                    tick_delta=self.idle_ticks, quiet=self.quiet, wakes=self.wakes)
        settled(operator.query(), 3, 0)
        if self.args.diagnostics:
            self.fault("F", "RECOVERED")
            check(self.renewed is not None, "no fresh replacement challenge")
            self.record("recovery_verified", expired=self.expired, peer=self.peer,
                        recovered=self.recovered, renewed=self.renewed)
        # Cross-check a new reversed pair through the same running supervisor.
        self.request("B")
        self.status()
        total = 10 if self.args.diagnostics else 5
        check(len(self.sequences) == total and len(self.failed) == int(self.args.diagnostics),
              "unexpected admission totals")
        settled(operator.query(), total, len(self.failed))
        if self.args.wake39:
            stop = operator.query("!")
            settled(stop, total, len(self.failed), 2, 1)
            epoch = stop[0]
            start = now_ns()
            time.sleep(0.95)
            first = operator.query("@")
            middle = now_ns()
            time.sleep((330 + secrets.randbelow(81)) / 1000)
            second = operator.query("@")
            end = now_ns()
            wake_counts(first, second, epoch, self.generation, int(self.args.diagnostics))
            incident = operator.query("#")
            expected = (epoch, self.fault_trace, 1, 2) if self.args.diagnostics else (epoch, 0, 0, 0)
            check(incident[:4] == expected and bool(self.fault_trace) == self.args.diagnostics,
                  "fault identity lost or wrongly settled by replacement")
            check(second[6] == 0, "stopped wake exceeded its declared deadline")
            check(self.lines.empty(), "primary traffic while stopped")
            self.record("stopped_wakes", first=first, second=second,
                        first_ns=middle-start, second_ns=end-middle)
            settled(operator.query(f"+{epoch:08X}"), total, len(self.failed), epoch)
            self.request("Q")
            total += 1
            self.status()
            settled(operator.query(), total, len(self.failed), epoch)
        check(self.proc.poll() is None, "QEMU exited during observation")
        return dict(boot=self.boot, tick=self.tick, accepted=total,
                    failed=len(self.failed), quiet=self.quiet, wakes=self.wakes,
                    captured=self.captured, late=self.missed, generation=self.generation,
                    peer_while_expired=self.peer, replacement_reply=self.renewed)


def gap_message(operator):
    # The primary deadline has already failed. An operator response cannot
    # rescue it or establish whether a missing primary request was received.
    try:
        state = operator.query()
    except (OSError, RuntimeError) as exc:
        return f"primary deadline, control unconfirmed ({exc}), cause unknown"
    return f"primary deadline, control answered ready={state[2]}, cause unknown"


def guest(args, record, log, errors, commands, reserved):
    lines = queue.Queue()
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(15)
        endpoint = f"tcp:127.0.0.1:{listener.getsockname()[1]},nodelay=on"
        command = args.qemu + ["-display", "none", "-serial", "stdio", "-serial", endpoint,
                               "-monitor", "none", "-no-reboot"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=errors) as proc:
            reader = threading.Thread(target=wire.capture, args=(proc.stdout, log, lines),
                                      daemon=True)
            reader.start()
            try:
                peer, address = listener.accept()
                with peer:
                    check(address[0] == "127.0.0.1", "unexpected control endpoint")
                    peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    observer = Progress(proc, lines, commands, args, record)
                    control = Operator(peer, reserved, record)
                    try:
                        result = observer.observe(control)
                    except PrimaryDeadline as exc:
                        if not hasattr(observer, "boot"):
                            raise
                        record("primary_deadline")
                        raise Inconclusive(gap_message(control)) from exc
                    peer.settimeout(0.05)
                    try:
                        extra = peer.recv(256)
                    except socket.timeout:
                        pass
                    else:
                        reserved.write(extra)
                        raise RuntimeError(f"unexpected control output or EOF: {extra!r}")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
                reader.join(timeout=3)
            check(not reader.is_alive() and not lines.empty() and lines.get_nowait() is None,
                  "extra or incomplete primary output")
            return result


def simulate_recovery(arch, mutation):
    """Exercise the real host fault protocol without launching a guest."""
    def status(tick, generation, done, failed, reason):
        return (f"STATUS tick={tick} paused=0 holders=3 caps=3 streams=0 queued=0 "
                f"outstanding=0 credits=64 completed={done} quiet=10 wakes={tick - 20} "
                f"gen={generation} reason={reason} missed=0 focus=0 origin=20 captured={tick - 20} "
                f"late=0 max_batch=1 lost=0 clock=irq failed={failed} frames=0 pinned=0")

    lines = queue.Queue()
    sent = []
    events = []
    config = argparse.Namespace(diagnostics=True, arch=arch)

    class Scripted(Progress):
        def send(self, cmd):
            if cmd == "?":
                lines.put(status(83, 2, 4, 1, "restarted") if sent else status(40, 1, 0, 0, "ok"))
                return
            n = int(cmd[1:], 16)
            check(n not in sent, "nonce reused")
            sent.append(n)
            if cmd[0] == "F":
                code, pc = (6, (1 << 39) + 4096) if arch == "x86_64" else (0xf2000001, 0x10000)
                lines.put(f"REPLY lane=P input={n} output={n+2} seq=2 decision=2 gen=1 sent=2 recv=3 tick=41")
                lines.put(f"FAILED lane=Q input={n} seq=1 decision=1 gen=1 sent=1 tick=41 reason=fault")
                lines.put(f"STALLED tick=41 gen=1 code={code} address={pc}")
                lines.put("EXPIRED tick=72")
                return
            seq = len(sent) + 1
            lane = cmd[0]
            gen = 2 if lane == "Q" else 1
            if mutation == "stale" and lane == "Q":
                gen = 1
            if mutation == "replay" and lane == "Q":
                n = sent[0]
            if mutation == "no_peer" and seq == 3:
                lines.put("RECOVERED gen=2 tick=80")
            tick = 73 if seq == 3 else 77 + seq
            if mutation == "early" and lane == "Q":
                tick = 80
            y = n + (1 if lane == "Q" else 2)
            lines.put(f"REPLY lane={lane} input={n} output={y} seq={seq} decision={seq} "
                      f"gen={gen} sent={seq * 2} recv={seq * 2 + 1} tick={tick}")
            if seq == 3:
                lines.put("RECOVERED gen=2 tick=80")

    observer = Scripted(None, lines, None, config, lambda tag, **entry: events.append((tag, entry)))
    observer.origin = observer.tick = 20
    with contextlib.redirect_stdout(io.StringIO()):
        observer.fault("F", "RECOVERED")
    check(observer.peer == 73 and observer.renewed == 81 and len(sent) == 4,
          "fixture failed to verify a fresh peer and replacement")


def self_test():
    def reject(fn, *args):
        try:
            fn(*args)
        except RuntimeError:
            return
        raise RuntimeError(f"unexpectedly accepted {args!r}")

    check(CLOCK.monotonic and not CLOCK.adjustable, "host clock is unsuitable")
    check(duration(0) == dict(raw_ns=0, elapsed_ns=None, below_resolution=True),
          "sub-resolution interval reported as successful zero")
    check(duration(RESOLUTION_NS)["elapsed_ns"] == RESOLUTION_NS, "resolution boundary")
    reject(duration, -1)
    for arch in ("x86_64", "aarch64"):
        simulate_recovery(arch, None)
        for mutation in ("stale", "replay", "no_peer", "early"):
            reject(simulate_recovery, arch, mutation)
    state = operator_state(b"? 1 0 1 10 9 1 0 10 0 0 17 84\n")
    settled(state, 10, 1)
    reject(settled, state, 9, 1)
    reject(operator_state, b"? 1 0 1 10 10 1 0 10 0 0 17 84\n")
    reject(operator_state, b"? 1 0 1 10 9 1 0 10 0 0 17 84\n?\n")
    reject(operator_state, b"! 2 1 1 10 9 1 0 10 0 0 50001 84\n", "!")
    first = (2, 1, 0, 20, 0, 800, 0, 1, 0, 2, 1)
    second = (2, 1, 1, 31, 0, 1200, 0, 2, 0, 2, 1)
    wake_counts(first, second, 2, 2, 1)
    for idx, bad in ((0, 1), (1, 0), (2, 0), (3, 20), (7, 0), (8, 1), (9, 1), (10, 0)):
        reject(wake_counts, first, second[:idx] + (bad,) + second[idx+1:], 2, 2, 1)

    class Silent:
        def query(self):
            raise Inconclusive("no operator answer")

    class Contact:
        def query(self):
            return state

    check("control unconfirmed" in gap_message(Silent()), "silence misclassified")
    check("control answered" in gap_message(Contact()), "operator contact missed")
    print("K5 self-test PASS synthetic recovery, stale/replay/early replies, operator, D5 and silence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=["aarch64", "x86_64"])
    parser.add_argument("--log", type=Path)
    parser.add_argument("--build")
    parser.add_argument("--diagnostics", action="store_true")
    parser.add_argument("--wake39", action="store_true", help="also require stopped D5 wake reports")
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("qemu", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if args.qemu[:1] == ["--"]:
        args.qemu = args.qemu[1:]
    if not (args.arch and args.log and args.build and args.qemu):
        parser.error("provide --arch, --log, --build and -- QEMU ...")
    args.log.parent.mkdir(parents=True, exist_ok=True)
    with (args.log.open("xb", buffering=0) as primary,
          args.log.with_suffix(".err").open("xb") as errors,
          args.log.with_suffix(".commands.log").open("x", encoding="ascii") as commands,
          args.log.with_suffix(".operator.log").open("xb", buffering=0) as reserved,
          args.log.with_suffix(".progress.jsonl").open("x", encoding="ascii") as events):
        def record(event, **details):
            print(json.dumps(dict(event=event, host_ns=now_ns(), **details)), file=events, flush=True)
        record("start", arch=args.arch, build=args.build, diagnostics=args.diagnostics,
               wake39=args.wake39, host_clock=CLOCK.implementation, resolution_ns=RESOLUTION_NS,
               wire_clock=time.get_clock_info("monotonic").implementation)
        try:
            check(CLOCK.monotonic and not CLOCK.adjustable, "host clock is unsuitable")
            result = guest(args, record, primary, errors, commands, reserved)
        except (Inconclusive, OSError) as exc:
            record("inconclusive", reason=str(exc))
            print(f"K5 INCONCLUSIVE {exc}", file=sys.stderr)
            return 2
        except RuntimeError as exc:
            record("failed", reason=str(exc))
            print(f"K5 FAIL {exc}", file=sys.stderr)
            return 1
        record("pass", **result)
        print(f"K5 PASS arch={args.arch} build={args.build} diagnostics={args.diagnostics} "
              f"wake39={args.wake39} {json.dumps(result, sort_keys=True)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
