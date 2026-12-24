#!/usr/bin/env python3
"""Exercise a running AIOS guest over bidirectional QEMU serial stdio."""

import argparse
import os
from pathlib import Path
import queue
import re
import secrets
import subprocess
import sys
import threading
import time


FAILURE = re.compile(
    r"panic contained|seed loop failed|vijnanamaya failed|manomaya failed|"
    r"baremetal failed|watchdog tripped|exception contained|watchdog disable failed"
)
READY = re.compile(r"AIOS_37_READY build=(\S+) boot=(\d+) tick=(\d+) mode=(normal|diagnostics)")
HANDOFF = re.compile(
    r"HANDOFF arch=(\S+) descriptors=(\d+) conventional=(\d+) reserved=(\d+) target_hz=100"
)
CALIBRATION = re.compile(r"CALIBRATION ticks=(\d+) counter_delta=(\d+)")
REPLY = re.compile(
    r"REPLY lane=([PQ]) input=(\d+) output=(\d+) seq=(\d+) decision=(\d+) "
    r"gen=(\d+) sent=(\d+) recv=(\d+) tick=(\d+)"
)
FAILED = re.compile(
    r"FAILED lane=([PQ]) input=(\d+) seq=(\d+) decision=(\d+) gen=(\d+) "
    r"sent=(\d+) tick=(\d+) reason=(\w+)"
)
STATUS = re.compile(
    r"STATUS tick=(\d+) paused=([01]) holders=(\d+) caps=(\d+) streams=(\d+) "
    r"queued=(\d+) outstanding=(\d+) credits=(\d+) completed=(\d+) "
    r"quiet=(\d+) wakes=(\d+) gen=(\d+) reason=(\S+) missed=(\d+) focus=(\d+) "
    r"origin=(\d+) captured=(\d+) late=(\d+) max_batch=(\d+) lost=(\d+) clock=irq failed=(\d+) frames=0 pinned=0"
)


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def capture(pipe, log, lines):
    """Keep a byte-exact guest transcript, separate from host commands and stderr."""
    try:
        while raw := pipe.readline(65536):
            log.write(raw)
            lines.put(raw.rstrip(b"\r\n").decode("ascii", errors="replace"))
    finally:
        lines.put(None)


class Probe:
    def __init__(self, proc, lines, commands, args):
        self.proc = proc
        self.lines = lines
        self.commands = commands
        self.args = args
        self.mode = "diagnostics" if args.diagnostics else "normal"
        self.generation = 1
        self.tick = self.quiet = self.wakes = self.pairs = self.stops = 0
        self.missed = self.captured = self.max_batch = 0
        self.nonces = set()
        self.sequences = set()
        self.failed = set()
        self.decisions = set()
        self.traces = set()

    def read(self, timeout=5):
        try:
            line = self.lines.get(timeout=max(0, timeout))
        except queue.Empty:
            raise RuntimeError("serial response timed out") from None
        check(line is not None, f"serial EOF, QEMU exit={self.proc.poll()}")
        check(not FAILURE.search(line), f"guest fault: {line}")
        return line

    def send(self, command):
        print(f"{time.monotonic():.6f} {command}", file=self.commands, flush=True)
        self.proc.stdin.write((command + "\n").encode("ascii"))
        self.proc.stdin.flush()

    def expect(self, value):
        line = self.read()
        check(line == value, f"expected {value!r}, got {line!r}")

    def start(self):
        deadline = time.monotonic() + (60 if self.args.arch == "aarch64" else 40)
        protected = set()
        contexts = port = False
        pool = short = replay = counter = False
        proof = False
        exited = handoff = armed = grounded = calibrated = ready3 = processes = False
        units = 0
        charged = reserved = False
        while time.monotonic() < deadline:
            line = self.read(deadline - time.monotonic())
            check(not line.startswith(("Synchronous Exception at ", "ASSERT [")), f"firmware fault: {line}")
            if not self.args.diagnostics:
                check(line not in {"AIOS_CYCLE2_COMPLETE", "AIOS_CYCLE3_COMPLETE", "fault injected"},
                      f"diagnostic fixture in normal boot: {line}")
            if line == "baremetal: exit_boot_services ok":
                check(not exited, "repeated firmware exit")
                exited = True
            elif line.startswith("HANDOFF "):
                match = HANDOFF.fullmatch(line)
                check(exited and match and match[1] == self.args.arch
                      and all(int(x) > 0 for x in match.groups()[1:]), f"bad handoff: {line}")
                handoff = True
            elif line == "stillness: irq wake armed":
                check(handoff, "wake armed before handoff")
                armed = True
            elif line == "AIOS_CYCLE35_GROUNDED":
                check(armed and not grounded, "missing IRQ wake or duplicate grounding")
                grounded = True
            elif line.startswith("K2_CLOCK "):
                m = re.fullmatch(r"K2_CLOCK intervals=10 counter_per_irq=([1-9]\d*) target_hz=100", line)
                check(grounded and not counter and m, f"invalid K2 clock: {line}")
                units = int(m[1])
                counter = True
            elif line.startswith("MAP_SHORT "):
                check(self.args.diagnostics and grounded and not short and not pool
                      and line == "MAP_SHORT offered=4 required=5 rejected=1", f"invalid shortage test: {line}")
                short = True
            elif line.startswith("MAP_POOL "):
                check(counter and not pool and not contexts, "unexpected frame pool installation")
                if self.args.diagnostics:
                    m = re.fullmatch(r"MAP_POOL source=final ordinary=(\d+),(\d+),(\d+),(\d+) reserve=(\d+) skipped=(\d+) task_pages=80", line)
                    check(short and m, f"missing pool evidence: {line}")
                    *ordinary, reserve, skipped = map(int, m.groups())
                    pages = [reserve, skipped, *ordinary]
                    check(sorted(set(pages)) == pages and all(pa > 0 and pa % 4096 == 0 for pa in pages),
                          f"invalid frame selection: {line}")
                else:
                    check(line == "MAP_POOL source=final ordinary=4 reserve=1 task_pages=80", f"bad pool: {line}")
                pool = True
            elif line.startswith("K7_REPLAY "):
                check(self.args.diagnostics and pool and not replay and not contexts and
                      line == "K7_REPLAY revoked=1 held=1 scrubbed=1 duplicate=refused reserve=intact frames=0 pinned=0",
                      f"invalid ownership trace: {line}")
                replay = True
            elif line.startswith("K3_READY "):
                check(pool and not contexts and not ready3 and replay == self.args.diagnostics
                      and line == "K3_READY slots=3 exits=3 q=4 t=20", f"incorrect process readiness: {line}")
                ready3 = True
            elif line.startswith("K3_CHARGE "):
                m = re.fullmatch(r"K3_CHARGE unit=ticks n=1000 slots=334,333,333 p50=(\d+) p99=(\d+) p999=(\d+) max=(\d+)", line)
                check(self.args.diagnostics and ready3 and not charged and not processes and m,
                      f"unexpected charge samples: {line}")
                ranks = list(map(int, m.groups()))
                check(ranks[0] > 0 and sorted(ranks) == ranks, f"bad process quantiles: {line}")
                charged = True
            elif line.startswith("K3_PROCESS "):
                m = re.fullmatch(r"K3_PROCESS preempted=3 blocked=3 resumed=3 cycles=1000 stale=1000 faults=([12]) denied=2 max_over=(\d+) limit=(\d+) ns=(\d+)", line)
                check(ready3 and charged and self.args.diagnostics and not processes and not protected and m,
                      f"bad lifecycle order or evidence: {line}")
                faults, over, limit, ns = map(int, m.groups())
                check(faults == (1 if self.args.arch == "x86_64" else 2)
                      and over <= limit == 4 * units and ns <= 40_000_100,
                      f"unexpected fault count or overrun: {line}")
                processes = True
                print(f"K3 {self.args.arch} {line}", flush=True)
            elif line.startswith("RESERVED "):
                check(ready3 and processes == self.args.diagnostics and not reserved and not contexts
                      and line == "RESERVED slots=2", f"missing private control images: {line}")
                reserved = True
            elif line.startswith("PROTECT "):
                m = re.fullmatch(r"PROTECT slot=([01]) code=(\d+) address=(\d+) preempt=(\d+) peer=([01])", line)
                check(m and replay and processes and self.args.diagnostics, "invalid protection evidence")
                slot, code, address, ticks, peer = map(int, m.groups())
                x86 = self.args.arch == "x86_64"
                expected = ((1 << 39) + (4 + 2*peer)*4096 - 8) if x86 else (0x21000 + 0x4000*peer - 16)
                check(slot not in protected and slot+peer == 1 and code == (14 if x86 else 0x92000007)
                      and address == expected and (3 if x86 else 2) <= ticks <= 10, f"wrong isolation proof: {line}")
                protected.add(slot)
                print(f"K3 {self.args.arch} {line}", flush=True)
            elif line.startswith("CONTEXTS "):
                check(grounded and pool and reserved and ready3 and processes == self.args.diagnostics and replay == self.args.diagnostics and not contexts and line == f"CONTEXTS arch={self.args.arch} slots=2", line)
                contexts = True
            elif line.startswith("IRQ_PROOF "):
                m = re.fullmatch(r"IRQ_PROOF captured=(\d+) late=(\d+) lost=0", line)
                check(self.args.diagnostics and m and int(m[1]) == int(m[2])+1 and int(m[2]) >= 8, "IRQ test failed")
                proof = True
                print(f"IRQ {self.args.arch} {line}", flush=True)
            elif line.startswith("CALIBRATION "):
                match = CALIBRATION.fullmatch(line)
                check(grounded and match and int(match[1]) >= 11 and int(match[2]) > 0,
                      f"invalid calibration: {line}")
                calibrated = True
            elif line.startswith("PORT "):
                check(contexts and not port and line == "PORT serial backend=emulated generation=1 rx=16 tx=768 dma=off", line)
                port = True
            elif line.startswith("AIOS_37_READY"):
                check(port, "missing scoped serial endpoint")
                match = READY.fullmatch(line)
                check(calibrated and match, f"invalid readiness or missing calibration: {line}")
                build, boot, tick, mode = match.groups()
                check(build == self.args.build and mode == self.mode, f"wrong image: {line}")
                check(contexts and protected == ({0, 1} if self.args.diagnostics else set()), "missing context proof")
                check(proof == self.args.diagnostics, "unexpected or missing IRQ proof")
                self.boot, self.tick = int(boot), int(tick)
                self.origin = self.tick
                return
        raise RuntimeError("guest did not reach readiness")

    def challenge(self, lane):
        while True:
            n = secrets.randbelow(0xFFFFFFFD) + 1
            if n not in self.nonces:
                self.nonces.add(n)
                break
        self.send(f"{lane}{n:08x}")
        return n

    def reply(self, lane, n, expected):
        line = self.read()
        match = REPLY.fullmatch(line)
        check(match and match[1] == lane, f"expected {lane} reply, got {line!r}")
        value, output, seq, decision, gen, sent, recv, tick = map(int, match.groups()[1:])
        check(value == n and output == n + (1 if lane == "Q" else 2), f"bad response: {line}")
        check(gen == (self.generation if lane == "Q" else 1), f"wrong generation: {line}")
        check(seq == expected and seq not in self.sequences, f"invalid sequence: {line}")
        check(decision and decision not in self.decisions, f"invalid decision: {line}")
        check(sent and recv and sent != recv and self.traces.isdisjoint((sent, recv)),
              f"invalid L1 traces: {line}")
        check(tick >= self.tick, f"clock regressed: {line}")
        self.tick = tick
        self.sequences.add(seq)
        self.decisions.add(decision)
        self.traces.update((sent, recv))
        return sent, recv

    def failure(self, lane, n, expected, reason):
        line = self.read()
        m = FAILED.fullmatch(line)
        check(m and m[1] == lane and m[8] == reason, f"invalid failed request: {line}")
        value, seq, decision, gen, sent, tick = map(int, m.groups()[1:7])
        check(value == n and seq == expected and seq not in self.sequences, f"wrong failed input: {line}")
        check(gen == (self.generation if lane == "Q" else 1) and tick >= self.tick,
              f"stale failed request: {line}")
        check(decision and decision not in self.decisions and sent and sent not in self.traces,
              f"missing or reused failure evidence: {line}")
        self.tick = tick
        self.failed.add(seq)
        self.sequences.add(seq)
        self.decisions.add(decision)
        self.traces.add(sent)
        return sent

    def request(self, lane):
        n = self.challenge(lane)
        expected = len(self.sequences) + 1
        if lane == "B":
            peer_sent, peer_recv = self.reply("P", n, expected + 1)
            main_sent, main_recv = self.reply("Q", n, expected)
            check(main_sent < peer_sent < peer_recv < main_recv, "missing concurrent admissions")
            self.pairs += 1
        else:
            self.reply(lane, n, expected)

    def status(self, paused=False, holders=3, peer_retired=False):
        self.send("?")
        line = self.read()
        match = STATUS.fullmatch(line)
        check(match, f"expected STATUS, got {line!r}")
        tick, stop, h, caps, streams, queued, pending, credits, done, quiet, wakes, gen = (
            map(int, match.groups()[:12])
        )
        missed, focus, origin, captured, late, peak, lost, failed = map(int, match.groups()[13:])
        check(origin == self.origin and captured == tick-origin and lost == 0, f"lost IRQ sample: {line}")
        check(late == missed and captured == wakes+late and peak >= self.max_batch and peak >= 1,
              f"incorrect batch accounting: {line}")
        self.captured, self.max_batch = captured, peak
        check(missed >= self.missed and focus == 0, f"stale progress or retained focus: {line}")
        self.missed = missed
        check(tick >= self.tick and quiet >= self.quiet and wakes >= self.wakes,
              f"progress counters regressed: {line}")
        check(stop == paused and gen == self.generation, f"wrong state: {line}")
        reason = "contained" if holders == 2 and not peer_retired else "ok" if gen == 1 else "restarted"
        check(match[13] == reason and credits <= 64, f"invalid service status: {line}")
        check((h, caps, streams, queued, pending) == (holders, holders, 0, 0, 0),
              f"resources did not return to baseline: {line}")
        check(failed == len(self.failed) and done + failed == len(self.sequences),
              f"accepted requests were not settled exactly once: {line}")
        self.tick, self.quiet, self.wakes, self.credits = tick, quiet, wakes, credits

    def override(self):
        self.send("!")
        self.expect("STOPPED")
        self.challenge("Q")
        self.expect("PAUSED")
        self.status(paused=True)
        self.send("R")
        self.expect("RESUMED")
        self.stops += 1
        self.request("Q")
        self.status()

    def idle_probe(self):
        self.status()
        start, tick, quiet, wakes = time.monotonic(), self.tick, self.quiet, self.wakes
        time.sleep(8)
        # QEMU clocks can run slowly under host contention. Require both bounds.
        self.status()
        while self.tick - tick <= 660:
            check(time.monotonic() - start < 40, "insufficient timer progress while idle")
            time.sleep(0.5)
            self.status()
        check(self.quiet > quiet and self.wakes > wakes, "no idle/wake progress")
        self.request("Q")
        self.idle_ticks = self.tick - tick
        self.idle_seconds = time.monotonic() - start
        check(self.idle_seconds >= 8 and self.idle_ticks > 660, "idle challenge too early")

    def fault(self, fault, outcome):
        self.status()
        start_tick = self.tick
        start = time.monotonic()
        # Diagnostic paired admission. P must succeed while Q exits with a real
        # CPU exception. Count the failed sequence separately from completed work.
        n = self.challenge(fault)
        seq = len(self.sequences) + 1
        p_sent, p_recv = self.reply("P", n, seq + 1)
        q_sent = self.failure("Q", n, seq, "fault")
        check(q_sent < p_sent < p_recv, "worker fault happened before both admissions")
        notice = re.fullmatch(r"STALLED tick=(\d+) gen=(\d+) code=(\d+) address=(\d+)", self.read())
        check(notice and int(notice[1]) == self.tick > start_tick, "missing stall observation")
        start_tick, gen, code, address = map(int, notice.groups())
        expected = (6, 14) if self.args.arch == "x86_64" else (0xf2000001, 0x92000007)
        x86 = self.args.arch == "x86_64"
        peer_stack = (1 << 39) + 6*4096 - 8 if x86 else 0x25000 - 16
        code_page = (1 << 39) + 4096 if x86 else 0x10000
        correct_address = (address == peer_stack if fault == "X" else code_page <= address < code_page + 4096)
        check(gen == self.generation and code == expected[int(fault == "X")] and correct_address,
              f"missing task exception for {fault}")
        print(f"K3 {self.args.arch} task=Q gen={gen} code={code} address={address}", flush=True)
        expired = re.fullmatch(r"EXPIRED tick=(\d+)", self.read())
        check(expired and int(expired[1]) > start_tick, "missing expired worker")
        self.request("P")  # Must finish after detection but before recovery.
        peer_tick = self.tick
        check(peer_tick > int(expired[1]), "no service while replacement pending")
        if fault == "X":
            probe = re.fullmatch(r"PROBE_FAILED gen=(\d+) reason=preempted tick=(\d+)", self.read())
            check(probe and int(probe[1]) == gen + 1 and int(probe[2]) > peer_tick,
                  "replacement overrun did not reach the retirement path")
            print(f"K3 {self.args.arch} replacement={probe[1]} preempted tick={probe[2]}", flush=True)
        line = self.read()
        match = re.fullmatch(outcome + r" gen=2 tick=(\d+)", line)
        check(match, f"expected {outcome}, got {line!r}")
        self.tick = int(match[1])
        check(self.tick > peer_tick > start_tick and self.tick - start_tick >= 30,
              f"invalid peer timing or early recovery: {line}")
        self.generation = 2
        if fault == "X":
            check(self.tick > int(probe[2]), "unverified replacement was not retired")
        print(f"J4 {self.args.arch} {outcome} elapsed_ms={(time.monotonic()-start)*1000:.1f} "
              f"window_ticks={self.tick-start_tick} peer_tick={peer_tick}", flush=True)
        if fault == "F":
            self.request("Q")
        else:
            self.challenge("Q")
            self.expect("UNAVAILABLE")
        self.request("P")
        self.status(holders=3 if fault == "F" else 2)

    def soak(self):
        start = time.monotonic()
        deadline = start + self.args.soak
        next_report = start + 60
        while time.monotonic() < deadline:
            quiet, wakes, tick = self.quiet, self.wakes, self.tick
            time.sleep(5)
            for _ in range(4):
                self.request("B")
            self.override()
            check(self.tick > tick and self.quiet > quiet and self.wakes > wakes,
                  "no idle/wake progress during soak")
            if time.monotonic() >= next_report:
                print(f"J4 {self.args.arch} soak={time.monotonic()-start:.1f}s "
                      f"tick={self.tick} replies={len(self.sequences)}", flush=True)
                next_report += 60

    def peer_overrun(self):
        self.request("B")
        self.status()
        n = self.challenge("T")
        p_sent = self.failure("P", n, 4, "preempted")
        q_sent, q_recv = self.reply("Q", n, 3)
        check(q_sent < p_sent < q_recv, "both admissions must precede a reply")
        retired = re.fullmatch(r"PEER_CONTAINED tick=(\d+)", self.read())
        check(retired and int(retired[1]) > self.tick, "missing retirement")
        self.challenge("P")
        self.expect("UNAVAILABLE")
        self.request("Q")
        self.send("!")
        self.expect("STOPPED")
        self.send("R")
        self.expect("RESUMED")
        self.status(holders=2, peer_retired=True)
        return (f"K3 PEER PASS arch={self.args.arch} build={self.args.build} "
                f"replies=4 failed=1 tick={self.tick} captured={self.captured} late={self.missed} lost=0")

    def run(self):
        self.start()
        if self.args.peer_overrun:
            return self.peer_overrun()
        start = time.monotonic()
        self.send("Q000000000")
        self.expect("REJECTED")
        self.send("Q1!R")
        self.expect("STOPPED")
        self.status(paused=True)
        self.send("C")
        self.expect("CANCELLED pending=0 issued=0")
        self.send("R")
        self.expect("RESUMED")
        self.stops += 1
        self.request("Q")
        self.request("P")
        self.request("B")
        self.idle_probe()
        self.override()
        if self.args.diagnostics:
            self.fault("F", "RECOVERED")
            self.fault("X", "CONTAINED")
        else:
            for command in ("F", "X", "F1234abcd", "X1234abcd", "T1234abcd"):
                self.send(command)
                self.expect("REJECTED")
            self.status()
            self.soak()
        # One last counter snapshot also catches late duplicate responses.
        self.status(holders=2 if self.args.diagnostics else 3)
        check(self.proc.poll() is None, "guest exited prematurely")
        return (f"J4 PASS arch={self.args.arch} mode={self.mode} build={self.args.build} "
                f"boot={self.boot} elapsed={time.monotonic()-start:.1f}s tick={self.tick} "
                f"idle={self.idle_seconds:.1f}s/{self.idle_ticks}ticks "
                f"replies={len(self.sequences)-len(self.failed)} failed={len(self.failed)} "
                f"reversed_pairs={self.pairs} stops={self.stops} "
                f"quiet={self.quiet} wakes={self.wakes} late={self.missed} captured={self.captured} max_batch={self.max_batch} lost=0 credits={self.credits}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=["aarch64", "x86_64"], required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--build", required=True)
    parser.add_argument("--diagnostics", action="store_true")
    parser.add_argument("--peer-overrun", action="store_true")
    parser.add_argument("--soak", type=int, default=os.getenv("AIOS_SOAK_SECONDS", "0"))
    parser.add_argument("qemu", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.peer_overrun and not args.diagnostics:
        parser.error("peer overrun requires diagnostics")
    command = args.qemu[1:] if args.qemu[:1] == ["--"] else args.qemu
    if not command or args.soak < 0 or (args.diagnostics and args.soak):
        parser.error("provide a QEMU command and use a nonnegative soak on normal images only")
    command += ["-display", "none", "-serial", "stdio", "-serial", os.environ.get("AIOS_SECOND_SERIAL", "null"), "-monitor", "none", "-no-reboot"]
    args.log.parent.mkdir(parents=True, exist_ok=True)
    lines = queue.Queue()
    with (args.log.open("wb", buffering=0) as log,
          args.log.with_suffix(".err").open("wb") as err,
          args.log.with_suffix(".commands.log").open("w", encoding="ascii") as commands,
          subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err) as proc):
        reader = threading.Thread(target=capture, args=(proc.stdout, log, lines), daemon=True)
        reader.start()
        try:
            summary = Probe(proc, lines, commands, args).run()
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            reader.join()
        check(lines.get_nowait() is None, "unexpected output after final status")
    print(summary, flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        sys.exit(f"J4 FAIL: {error}")
