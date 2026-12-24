#!/usr/bin/env python3
"""Independent finite replay of K7.lean v1. Python 3.9+, stdlib only.

Run python explore.py next to K7.lean. JSON on stdout. State keys are the
complete 12-byte projection, never hashes. All labels that can change any
reachable state are enumerated, including both ordinary permission values.
Other Nat arguments (zero, sentinel or above limit) always stutter: Current
requires admission, Owns requires a real allocation, Pinned a real pin.
No symmetry reduction, bound on trace length or assumption of progress.
This checks the transcription only, without a Rust or Lean refinement proof.
"""

from collections import Counter, deque
from hashlib import sha256
from itertools import product
import json
from math import comb
from pathlib import Path
from time import monotonic
from typing import NamedTuple

LEAN = "af2dc16c156243359c9743e6731d9f3fc38bda1c63815e6f81f551d9f406ced5"
MAX_STATES = 250_000
SECONDS = 90
WORKERS = range(2)
CALLERS = range(1, 5)  # Q1, Q2, P1, P2
VALID = (1, 2)
SLOTS = (3, 6, 9)  # byte offsets of A, B, reserve
SLOT = dict(zip(SLOTS, "ABR"))
# Q and P life phases 0..4 = off1, on1, off2, on2, off3.
# Then issued and three triples (generation, owner or 0, serial or 0).
INITIAL = bytes(12)
EPOCH = "reuse a revoked actor epoch"
DROP = "release an unsettled pin on revoke"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


class Event(NamedTuple):
    kind: str
    actor: int = 0
    slot: int = 0
    gen: int = 0
    serial: int = 0
    reserved: bool = False

    def label(self):
        parts = [self.kind]
        if self.kind == "admit":
            parts.append("QP"[self.actor])
        elif self.actor:
            parts.append(("Q1", "Q2", "P1", "P2")[self.actor - 1])
        if self.slot:
            parts.append(SLOT[self.slot] + (str(self.gen) if self.gen else ""))
        if self.serial:
            parts.append(str(self.serial))
        if self.kind == "allocate":
            parts.append(str(self.reserved).lower())
        return " ".join(parts)


EVENTS = (
    [Event("admit", w) for w in WORKERS]
    + [Event("revoke", c) for c in CALLERS]
    + [Event("allocate", c, i, reserved=b) for c, i, b in product(CALLERS, SLOTS, (False, True))]
    + [Event(k, c, i, g) for k, c, i, g in product(("release", "pin"), CALLERS, SLOTS, VALID)]
    + [Event("settle", 0, i, g, n) for i, g, n in product(SLOTS, VALID, VALID)]
    + [Event("idle")]
)
BY_LABEL = {e.label(): e for e in EVENTS}


def current(s, c):
    return s[(c - 1) // 2] == 1 + 2 * ((c - 1) % 2)


def step(s, e, fault=None):
    k, c, i, g, n, reserve = e
    if k == "idle":
        return s
    if k == "admit":
        if s[c] not in (0, 2):
            return s
        t = bytearray(s)
        t[c] += 1
    elif k == "settle":
        if s[i] != g or s[i + 2] != n:
            return s
        t = bytearray(s)
        t[i + 2] = 0
    elif not current(s, c):
        return s
    elif k == "revoke":
        t = bytearray(s)
        t[(c - 1) // 2] += -1 if fault == EPOCH else 1
        for j in SLOTS:
            if s[j + 1] == c:
                t[j + 1] = 0
                if fault == DROP:
                    t[j + 2] = 0
    elif k == "allocate":
        if s[i + 1] or s[i + 2] or s[i] >= 2 or (i == 9 and not reserve):
            return s
        t = bytearray(s)
        t[i] += 1
        t[i + 1] = c
    elif s[i] != g or s[i + 1] != c:
        return s
    elif k == "release":
        t = bytearray(s)
        t[i + 1] = 0
    elif k == "pin":
        if s[i + 2] or s[2] >= 2:
            return s
        t = bytearray(s)
        t[2] += 1
        t[i + 2] = t[2]
    else:
        raise RuntimeError(k)
    return bytes(t)


def counts(s, pool):
    free = owned = retiring = pins = 0
    for i in pool:
        owner, active = s[i + 1], s[i + 2]
        free += not owner and not active
        owned += bool(owner)
        retiring += not owner and bool(active)
        pins += bool(active)
    return [free, owned, retiring, pins]


def invariant(s):
    require(s[0] <= 4 and s[1] <= 4 and s[2] <= 2, "life or issue bound")
    active = set()
    for j in SLOTS:
        g, c, n = s[j:j+3]
        require(g <= 2 and (g or not (c or n)), "page generation")
        require(not c or current(s, c), "OwnersLive")
        require(n <= s[2] and (not n or n not in active), "IssuedPins or serial reuse")
        active.add(n)
    for pool in (SLOTS[:2], SLOTS[2:]):
        free, owned, retiring, pins = counts(s, pool)
        require(free + owned + retiring == len(pool) and pins <= owned + retiring, "Conserved")


def check_edge(s, e, t, changes):
    # Local closure suffices for arbitrary continuation: epochs never decrease,
    # retired generations cannot be re-owned, and spent serials stay spent.
    k, c, i, g, n, reserve = e
    if k == "revoke" and t[(c-1)//2] // 2 <= s[(c-1)//2] // 2:
        return "generationSafe"
    for w in WORKERS:
        require(s[w] // 2 <= t[w] // 2, "epochStep")
    require(t[2] == s[2] + (k == "pin"), "issue counter")
    for j in SLOTS:
        old, owner, held = s[j:j+3]
        new, who, active = t[j:j+3]
        exact = k == "settle" and i == j and g == old and n == held
        if held and not exact and (new != old or active != held):
            return "pinnedUntilSettlement"
        require(new >= old and (new > old or not who or who == owner), "oldHandle")
        require(not active or active == held or active > s[2], "spentStep")
        if k == "revoke" and owner == c or k == "release" and i == j:
            require(not who and new == old, "retire")
        if k == "allocate" and i == j:
            require(not (owner or held) and new == old+1 and who == c and not active
                    and (j != 9 or reserve), "fresh")
            change = "fresh"
        elif k == "pin" and i == j:
            require((new, who) == (old, owner) and not held and active == t[2], "attach")
            change = "attach"
        elif k == "settle" and i == j:
            require(exact and not active and (new, who) == (old, owner), "detach")
            change = "detach"
        elif owner and not who:
            require(k in ("revoke", "release") and (old, held) == (new, active), "dropOwner")
            change = "dropOwner"
        else:
            require((old, owner, held) == (new, who, active), "unrelated page")
            change = "elsewhere" if k == "pin" else "keep"
        changes[change] += 1
    return None


def snapshot(s):
    return dict(state=list(s), ordinary=counts(s, SLOTS[:2]), reserve=counts(s, SLOTS[2:]))


def replay(events, fault=None):
    s = INITIAL
    rows = []
    for e in events:
        t = step(s, e, fault)
        rows.append(dict(event=e.label(), changed=s != t, **snapshot(t)))
        s = t
    return rows


def witness():
    labels = ("admit Q", "allocate Q1 A false", "pin Q1 A1", "revoke Q1", "admit Q",
              "idle", "allocate Q2 A false", "settle A1 1", "allocate Q1 A false",
              "allocate Q2 A false", "pin Q2 A2", "settle A1 1")
    rows = replay([BY_LABEL[label] for label in labels])
    for end, want in ((3, [1, 0, 1, 1, 1, 1]), (7, [3, 0, 1, 1, 0, 1]),
                      (12, [3, 0, 2, 2, 2, 2])):
        require(rows[end-1]["state"] == want + [0]*6, "Lean witness snapshot")
    require([r["changed"] for r in rows] == [i not in (6, 7, 9, 12) for i in range(1, 13)],
            "Lean witness stutters")
    return rows


def counterexample(s, e, parents, fault, failure):
    trace = [e]
    while s != INITIAL:
        s, prev = parents[s]
        trace.append(prev)
    trace.reverse()
    want = ("generationSafe", 2) if fault == EPOCH else ("pinnedUntilSettlement", 4)
    require(fault and (failure, len(trace)) == want, (failure, trace))
    result = dict(rule=fault, property=failure, shortest_depth=len(trace),
                  mutant=replay(trace, fault), reference=replay(trace))
    if fault == EPOCH:
        # One more call demonstrates the retired identity actually returning.
        plus = trace + [BY_LABEL["admit Q"]]
        require(current(step(bytes(result["mutant"][-1]["state"]), plus[-1]), 1),
                "expected reactivation")
        result["reactivation"] = replay(plus, fault)[-1]
        result["reference_readmission"] = replay(plus)[-1]
    return result


def state_bound():
    """Independent combinatorial upper bound by serial high-water mark.

    If nobody has ever been admitted only the initial state is possible.
    Otherwise m slots have a positive generation, with 2 generations and
    any current owner or none. For serial 1 it is settled or on one of m
    slots. For serial 2 both, one or neither pin can remain, on distinct
    slots. With m=1 the first pin cannot survive issuance of the second.
    """
    bounds = [1, 0, 0]
    for q, p in product(range(5), repeat=2):
        if q == p == 0:
            continue
        live = q % 2 + p % 2
        for m in range(4):
            choices = comb(3, m) * (2 * (live + 1))**m
            bounds[0] += choices
            if m:
                bounds[1] += choices * (1 + m)
                bounds[2] += choices * (1 + 2*m + m*(m-1) - (m == 1))
    return bounds


def explore(deadline, fault=None):
    queue = deque([INITIAL])
    seen = {INITIAL}
    parents = {}  # only needed for the two shallow negative runs
    changes, changed = Counter(), Counter()
    depths = []
    issued = [0, 0, 0]
    pairs = 0
    expanded = 0
    while queue:
        depths.append(len(queue))
        for _ in range(len(queue)):
            s = queue.popleft()
            if expanded % 128 == 0:
                require(monotonic() < deadline, f"timeout with {len(queue)+1} pending")
            invariant(s)
            issued[s[2]] += 1
            edges = {s}  # idle always exists
            for e in EVENTS:
                t = step(s, e, fault)
                if t == s:
                    continue
                failed = check_edge(s, e, t, changes)
                if failed:
                    return counterexample(s, e, parents, fault, failed)
                changed[e.kind] += 1
                edges.add(t)
                if t not in seen:
                    require(len(seen) < MAX_STATES, "state limit reached before closure")
                    seen.add(t)
                    queue.append(t)
                    if fault:
                        parents[t] = s, e
            expanded += 1
            pairs += len(edges)
    require(not fault, "mutation survived")
    require(expanded == len(seen) == sum(depths), "BFS closure")
    require(issued == state_bound(), "counts differ from independent state bound")
    labels = Counter(e.kind for e in EVENTS)
    total = expanded * len(EVENTS)
    stutters = total - sum(changed.values())
    changes["keep"] += len(SLOTS) * stutters
    require(sum(changes.values()) == 3 * total, "projection count")
    return dict(visited=len(seen), expanded=expanded, frontier=len(queue), states_by_issued=issued,
                max_shortest_depth=len(depths)-1, depth_histogram=depths,
                event_labels=len(EVENTS), labels_by_kind=labels, labelled_edges=total,
                changed=sum(changed.values()), changed_by_kind=changed, stutters=stutters,
                idle=expanded, rejected=stutters-expanded, distinct_state_pairs=pairs,
                page_changes=changes)


def main():
    source = Path(__file__).with_name("K7.lean").read_text(encoding="utf-8")
    require(sha256(source.encode()).hexdigest() == LEAN, "review K7.lean changes before replay")
    require(len(BY_LABEL) == len(EVENTS) == 91, "unexpected event alphabet")
    deadline = monotonic() + SECONDS
    report = dict(
        model="K7 v1 independent transcription", lean_sha256_lf=LEAN,
        dimensions="2 workers x 5 phases each, 3 issued values, 3 slots x (3 generations x 5 owners x 3 pins)",
        state_layout="Q phase, P phase, issued, then A B R each generation/owner/pin. Owner 0/Q1/Q2/P1/P2. Phase off1/on1/off2/on2/off3.",
        counts_layout="free, owned, retiring, pins",
        bfs=explore(deadline), witness=witness(),
        mutants=[explore(deadline, rule) for rule in (EPOCH, DROP)])
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
