use super::*;

fn step(service: &mut Service, k: &mut Kernel, input: &str) -> String {
    let now = service.tick + 1;
    let mut bytes = input.bytes();
    let mut out = String::new();
    service
        .pulse(k, now, || bytes.next(), &mut out)
        .unwrap_or_else(|e| panic!("tick {now}, {input:?}: {e:?}"));
    out
}

#[test]
fn no_mailbox_send_without_room_for_its_receipt() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let a = k.accept().unwrap();
    let b = k.accept().unwrap();
    let before = k.counts();
    s.tick = 1;
    assert!(s.issue(&mut k, WORKER, 7).is_err());
    assert_eq!(k.counts(), before);
    assert_eq!((k.pending_len(WORKER), s.seq), (0, 0));
    assert!(k.cancel_unissued(a) && k.cancel_unissued(b));
    assert!(step(&mut s, &mut k, "Q00000007\n").contains("output=8 seq=1"));
    assert_eq!((k.counts().issued, k.counts().pending()), (1, 0));
}
#[test]
fn revoked_reply_right_rejects_only_that_attempt_and_settles_its_sibling() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let (caller, cap) = s.b.caller(PEER).unwrap();
    assert!(k.revoke_capability(caller, cap));
    let log = step(&mut s, &mut k, "B00000007\n");
    assert!(log.starts_with("REPLY lane=Q input=7 output=8 seq=1 decision=1"));
    assert!(log.ends_with("REJECTED\n"));
    assert_eq!(step(&mut s, &mut k, "P00000007\n"), "REJECTED\n");
    assert_eq!(
        (s.attempt, s.seq, s.outstanding(), k.pending_len(PEER)),
        (3, 1, 0, 0)
    );
    assert!(step(&mut s, &mut k, "Q00000007\n").contains("output=8 seq=2 decision=2"));
    assert!(step(&mut s, &mut k, "?\n").contains("frames=0 pinned=0"));
}

#[test]
fn revoked_witness_cannot_certify_a_replacement_or_halt_control() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000007\n");
    let (caller, cap) = s.b.caller(PEER).unwrap();
    assert!(k.revoke_capability(caller, cap));
    assert!(step(&mut s, &mut k, "F\n").starts_with("STALLED"));
    let mut log = String::new();
    for _ in 0..45 {
        log.push_str(&step(&mut s, &mut k, ""));
    }
    assert!(log.contains("CONTAINED gen=1") && !log.contains("RECOVERED"));
    assert!(s.b.caller(WORKER).is_none() && !k.is_admitted(WORKER));
    assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
    assert!(step(&mut s, &mut k, "\n?\n").contains("paused=1"));
}

#[test]
fn withheld_perception_creates_no_send_or_debt_and_preserves_override() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    for _ in 0..3 {
        s.mind.record_viparyaya(CLIENT);
    }
    assert_eq!(step(&mut s, &mut k, "Q00000008\n"), "REJECTED\n");
    assert_eq!(
        (s.seq, s.decisions, s.outstanding(), k.pending_len(WORKER)),
        (0, 0, 0, 0)
    );
    assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
}

#[test]
fn actual_irq_log_to_live_service_consumes_each_sample_without_inventing_work() {
    use aios_kernel::watchdog::{irq_ticks, on_timer_irq};
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let first = irq_ticks();
    s.bind_timer(first).unwrap();
    for _ in 0..3 {
        assert!(on_timer_irq())
    }
    let mut report = String::new();
    let mut input = "?\n".bytes();
    s.pulse(&mut k, first + 3, || input.next(), &mut report)
        .unwrap();
    assert!(report.contains("wakes=1"));
    assert!(report.contains("captured=3 late=2 max_batch=3 lost=0 clock=irq"));
    assert_eq!(
        s.pulse(&mut k, first + 3, || None, &mut report),
        Err(Error::Time)
    );
    assert!(matches!(
        s.pulse(&mut k, first + 4, || None, &mut report),
        Err(Error::Capture {
            reason: aios_kernel::samples::CaptureError::NotRecorded,
            ..
        })
    ));
    assert_eq!((s.tick, s.wakes, s.completed), (first + 3, 1, 0));
}

#[test]
fn j4_real_l1_assigns_both_legs_before_reverse_completion() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let out = step(&mut s, &mut k, "Bffffffff\n");
    assert_eq!(out,"REPLY lane=P input=4294967295 output=4294967297 seq=2 decision=2 gen=1 sent=2 recv=3 tick=1\nREPLY lane=Q input=4294967295 output=4294967296 seq=1 decision=1 gen=1 sent=1 recv=4 tick=1\n");
    for _ in 0..700 {
        assert!(step(&mut s, &mut k, "").is_empty());
    }
    assert!(step(&mut s, &mut k, "Q00000007\n").contains("input=7 output=8 seq=3"));
    assert!(
        step(&mut s, &mut k, "?\n").contains("holders=3 caps=3 streams=0 queued=0 outstanding=0")
    );
}

#[test]
fn j4_two_distinct_worker_failures_leave_the_peer_live() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let (original, _) = s.b.caller(WORKER).unwrap();
    step(&mut s, &mut k, "B00000008\n");
    for (fault, notice) in [("F\n", "RECOVERED gen=2"), ("X\n", "CONTAINED gen=2")] {
        assert!(step(&mut s, &mut k, fault).starts_with("STALLED tick="));
        assert!(step(&mut s, &mut k, "P0000000a\n").contains("lane=P input=10 output=12"));
        let mut log = String::new();
        for _ in 0..65 {
            log.push_str(&step(&mut s, &mut k, ""));
        }
        assert!(
            log.starts_with("EXPIRED tick=") && log.contains(notice),
            "{log}"
        );
        assert!(!k.caller_is_live(original));
        let q = step(&mut s, &mut k, "Q00000011\n");
        if fault == "F\n" {
            assert!(q.contains("gen=2"));
            assert_eq!(k.holder_slots_in_use(), 3);
        } else {
            assert_eq!(q, "UNAVAILABLE\n");
            assert_eq!(k.holder_slots_in_use(), 2);
        }
        assert!(step(&mut s, &mut k, "P00000003\n").contains("output=5"));
    }
}

#[test]
fn stop_and_status_bypass_a_full_mind_even_during_a_partial_frame() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    assert!(step(&mut s, &mut k, "Q0000").is_empty());
    for i in 0..11 {
        s.mind
            .perceive_event(&SensoryEvent {
                channel: SensoryChannel::Rasana,
                source_entity: CLIENT,
                band: BAND,
                trace_id: i + 1,
                word: i,
                tick: s.tick,
                epistemic: EpistemicSource::Pratyaksha,
                well_formed: true,
            })
            .unwrap();
    }
    assert_eq!(s.mind.focus().normal_count(), 11);
    assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
    assert_eq!(step(&mut s, &mut k, "R\n"), "");
    assert_eq!(step(&mut s, &mut k, "Q0000000a\n"), "PAUSED\n");
    assert!(step(&mut s, &mut k, "?\n").contains("paused=1"));
    assert_eq!(s.completed, 0);
    assert_eq!(s.mind.focus().normal_count(), 11);
    assert_eq!(step(&mut s, &mut k, "R\n"), "RESUMED\n");
    assert_eq!(step(&mut s, &mut k, "Q0000000a\n"), "DEFERRED\n");
    assert_eq!(
        step(&mut s, &mut k, "C\n"),
        "CANCELLED pending=11 issued=0\n"
    );
    assert!(step(&mut s, &mut k, "Q0000000a\n").contains("output=11"));
}

#[test]
fn uart_failure_does_not_retry_an_already_completed_effect() {
    struct Disconnected;
    impl Write for Disconnected {
        fn write_str(&mut self, _: &str) -> core::fmt::Result {
            Err(core::fmt::Error)
        }
    }
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let mut bytes = "Q00000008\n".bytes();
    assert_eq!(
        s.pulse(&mut k, 1, || bytes.next(), &mut Disconnected),
        Err(Error::Output)
    );
    use aios_vijnanamaya::d5::{Outcome, Reason};
    let [input, grant, worker, output] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_eq!(
        (input.trace, grant.trace, worker.trace),
        (output.trace, output.trace, output.trace)
    );
    assert_eq!(worker.outcome, Outcome::Completed);
    assert_eq!(
        (output.reason, output.outcome),
        (Reason::Output, Outcome::Failed)
    );
    assert_eq!(s.next_report(), None);
    let mut log = String::new();
    let mut status = "?\n".bytes();
    s.pulse(&mut k, 8, || status.next(), &mut log).unwrap();
    assert!(log.contains("completed=1"));
    assert!(log.contains("missed=6"));
    assert_eq!(s.seq, s.completed);
    assert_eq!(k.pending_len(CLIENT), 0);
}

#[test]
fn old_partial_frames_cannot_regain_freshness_or_cross_restart() {
    let mut s = Console::default();
    for (time, generation) in [(66, 1), (2, 2)] {
        for byte in b"Q0000" {
            assert_eq!(s.push(*byte, 1, 1), None);
        }
        for byte in b"0000" {
            assert_eq!(s.push(*byte, time, generation), None);
        }
        assert_eq!(s.push(b'\n', time, generation), Some(Command::Reject));
    }
}

#[test]
fn partial_malformed_and_overlong_commands_cannot_issue_work() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    for input in ["Q12\n", "Q0000000g\n", "B000000000\n", "X\n"] {
        assert_eq!(step(&mut s, &mut k, input), "REJECTED\n");
    }
    assert_eq!(s.seq, 0);
    assert!(step(&mut s, &mut k, "Q000").is_empty());
    assert!(step(&mut s, &mut k, "0000A\n").contains("input=10 output=11"));
    assert_eq!(
        s.pulse(&mut k, s.tick, || None, &mut String::new()),
        Err(Error::Time)
    );
}

#[test]
fn identical_replies_cannot_be_substituted_and_expired_results_do_not_commit() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "");
    let first = s.issue(&mut k, WORKER, 99).unwrap();
    let second = s.issue(&mut k, WORKER, 99).unwrap();
    let r1 = first
        .respond(&mut s.b, &mut k, &mut s.workers, TaskOp::Run)
        .unwrap();
    let r2 = second
        .respond(&mut s.b, &mut k, &mut s.workers, TaskOp::Run)
        .unwrap();
    let mut out = String::new();
    assert_eq!(
        s.complete(&mut k, &mut out, second, r1),
        Err(Error::Correlation)
    );
    assert_eq!(k.pending_len(CLIENT), 2);
    s.tick += 1;
    assert_eq!(
        s.complete(&mut k, &mut out, first, r2),
        Err(Error::Correlation)
    );
    assert_eq!(s.completed, 0);
    assert!(out.is_empty());
}

#[test]
fn an_expired_reply_from_the_correct_worker_cannot_complete() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "");
    let pending = s.issue(&mut k, PEER, 99).unwrap();
    let response = pending
        .respond(&mut s.b, &mut k, &mut s.workers, TaskOp::Run)
        .unwrap();
    s.tick += 1;
    let mut log = String::new();
    s.complete(&mut k, &mut log, pending, response).unwrap();
    assert!(log.starts_with("FAILED lane=P ") && log.contains("reason=late"));
    use aios_vijnanamaya::d5::{Deadline, Outcome, Reason, Source};
    let rejected = s.next_report().unwrap();
    assert_eq!(
        (
            rejected.source,
            rejected.reason,
            rejected.outcome,
            rejected.deadline
        ),
        (
            Source::Supervisor,
            Reason::Deadline,
            Outcome::Expired,
            Deadline::Tick(s.tick)
        )
    );
    assert_eq!(
        (s.failed, s.outstanding(), k.pending_len(CLIENT)),
        (1, 0, 0)
    );
    assert_eq!(s.completed, 0);
    assert!(step(&mut s, &mut k, "Q00000005\n").contains("output=6 seq=2"));
}

#[test]
fn admitted_fault_and_failed_restart_settle_once_without_stranding_peer() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000004\n");
    for (command, outcome) in [("F00000005\n", "RECOVERED"), ("X00000006\n", "CONTAINED")] {
        let log = step(&mut s, &mut k, command);
        assert!(log.starts_with("REPLY lane=P ") && log.contains("\nFAILED lane=Q "));
        assert!(log.contains("reason=fault\nSTALLED") && !log.contains("REPLY lane=Q"));
        assert_eq!(
            (
                s.outstanding(),
                k.pending_len(CLIENT),
                k.pending_len(WORKER),
                k.pending_len(PEER)
            ),
            (0, 0, 0, 0)
        );
        let mut recovery = String::new();
        for _ in 0..50 {
            recovery.push_str(&step(&mut s, &mut k, ""));
        }
        assert!(recovery.contains(outcome), "{recovery}");
        if command.starts_with('X') {
            assert!(recovery.contains("PROBE_FAILED gen=3 reason=preempted"));
            assert!(!recovery.contains("RECOVERED"));
            assert!(s.b.is_quarantined(WORKER));
            assert_eq!(k.holder_slots_in_use(), 2);
            assert_eq!(s.generation, 2);
        }
        assert!(step(&mut s, &mut k, "P00000006\n").contains("output=8"));
    }
    assert_eq!((s.failed, s.completed, s.seq), (2, 6, 8));
}

#[test]
fn peer_preemption_preserves_main_reply_sequence_and_control() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000004\n");
    step(&mut s, &mut k, "!");
    assert_eq!(step(&mut s, &mut k, "\nT00000005\n"), "PAUSED\n");
    step(&mut s, &mut k, "R\n");
    let log = step(&mut s, &mut k, "T00000005\n");
    assert!(log.starts_with("FAILED lane=P input=5 seq=4") && log.contains("reason=preempted"));
    assert!(log.contains("REPLY lane=Q input=5 output=6 seq=3"));
    assert_eq!(step(&mut s, &mut k, "P00000006\n"), "UNAVAILABLE\n");
    for _ in 0..6 {
        step(&mut s, &mut k, "");
    }
    assert!(s.b.is_quarantined(PEER));
    assert_eq!(k.holder_slots_in_use(), 2);
    assert_eq!((s.outstanding(), s.failed, s.completed), (0, 1, 3));
    assert!(step(&mut s, &mut k, "Q00000007\n").contains("output=8 seq=5"));
    assert_eq!(
        step(&mut s, &mut k, "C\n"),
        "CANCELLED pending=0 issued=0\n"
    );
}

#[test]
fn same_payload_with_a_different_l1_trace_never_completes() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let a = Transfer::issue(&mut s.b, &mut k, CLIENT, PEER, IpcOp::Ping, 1, 5).unwrap();
    let b = Transfer::issue(&mut s.b, &mut k, CLIENT, PEER, IpcOp::Ping, 1, 6).unwrap();
    let first = a.receive(&mut s.b, &mut k).unwrap();
    assert_eq!(b.verify(first), Err(Error::Correlation));
    b.receive(&mut s.b, &mut k).unwrap();
    assert_eq!(s.completed, 0);
}

#[test]
fn observer_tracks_reversed_completions_and_new_generation_without_payloads() {
    use aios_vijnanamaya::d5::{Outcome, Reason, Recovery};
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000004\n");
    let first = s.next_report().unwrap();
    let a = s.next_report().unwrap();
    let second = s.next_report().unwrap();
    let b = s.next_report().unwrap();
    assert_eq!((first.trace, second.trace), (a.trace, b.trace));
    assert_eq!((first.queue, second.queue), (0, 1));
    assert_eq!((first.budget, second.budget), (a.budget + 1, b.budget + 1));
    assert_eq!(
        (first.reason, second.reason),
        (Reason::Input, Reason::Input)
    );
    let c = s.next_report().unwrap();
    let d = s.next_report().unwrap();
    assert_ne!(a.trace, b.trace);
    assert_eq!((a.trace, b.trace), (d.trace, c.trace));
    assert_eq!((a.cost, b.cost, c.cost, d.cost), (1, 1, 0, 0));
    assert_eq!((a.queue, b.queue, c.queue, d.queue), (1, 2, 1, 0));
    assert!(step(&mut s, &mut k, "F00000005\n").contains("STALLED"));
    let input = s.next_report().unwrap();
    let issued = s.next_report().unwrap();
    assert_eq!(input.trace, issued.trace);
    let _input_peer = s.next_report().unwrap();
    let _peer = s.next_report().unwrap();
    assert_eq!(s.next_report().unwrap().outcome, Outcome::Completed);
    let fault = s.next_report().unwrap();
    assert_eq!(
        (fault.trace, fault.outcome),
        (issued.trace, Outcome::Failed)
    );
    for _ in 0..50 {
        step(&mut s, &mut k, "");
    }
    let live = s.next_report().unwrap();
    assert_eq!(
        (live.trace, live.reason, live.recovery),
        (fault.trace, Reason::Probe, Recovery::Recovered)
    );
    assert_eq!(live.outcome, Outcome::ProbePassed);
    assert_eq!(
        s.last_incident(),
        (fault.trace, fault.generation, live.generation)
    );
    assert!(live.generation > fault.generation);
    assert_eq!(s.observer_counts(), (Default::default(), 2, 1));
    assert!(step(&mut s, &mut k, "Q00000006\n").contains("output=7"));
    assert_ne!(s.next_report().unwrap().trace, live.trace);
}

#[test]
fn full_observer_never_blocks_stop_or_acceptance() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    for _ in 0..3 {
        assert_eq!(
            step(&mut s, &mut k, "B00000002\n").matches("REPLY").count(),
            2
        );
    }
    assert_eq!(s.observer_counts().0.overflow, 10);
    assert!(step(&mut s, &mut k, "!").starts_with("STOPPED"));
    let stopped = k.counts();
    // Stop is immediate. Bytes before the first delimiter belong to
    // the cancelled line, even if they look like a complete command.
    assert_eq!(step(&mut s, &mut k, "Q00000002\n"), "");
    assert_eq!(k.counts(), stopped);
    assert_eq!(step(&mut s, &mut k, "Q00000002\n"), "PAUSED\n");
    assert_eq!(k.counts(), stopped);
    assert_eq!(k.counts().pending(), 0);
}

#[test]
fn refusal_observes_pre_admission_and_never_borrows_an_accepted_trace() {
    use aios_vijnanamaya::d5::{Deadline, Outcome, Reason, Source};
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let (caller, cap) = s.b.caller(PEER).unwrap();
    assert!(k.revoke_capability(caller, cap));
    let response = step(&mut s, &mut k, "B00000007\n");
    assert!(response.ends_with("REJECTED\n"));
    let [q, grant, p, declined, worker] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_ne!(q.trace, 0);
    assert_eq!((q.trace, grant.trace), (worker.trace, worker.trace));
    assert_eq!(
        (p.source, p.reason, p.queue),
        (Source::Device, Reason::Input, 1)
    );
    assert_eq!(
        (declined.reason, declined.outcome),
        (Reason::Refused, Outcome::Refused)
    );
    for event in [p, declined] {
        assert_eq!(
            (event.trace, event.cost, event.deadline),
            (0, 0, Deadline::None)
        );
    }
    assert_eq!(s.next_report(), None);
    for text in ["P00000001\n", "Qx\n"] {
        assert_eq!(step(&mut s, &mut k, text), "REJECTED\n");
        assert_eq!(s.next_report().unwrap().reason, Reason::Input);
        let refusal = s.next_report().unwrap();
        assert_eq!(
            (refusal.reason, refusal.trace, refusal.cost),
            (Reason::Refused, 0, 0)
        );
        assert_eq!(s.next_report(), None);
    }
    assert_eq!((k.counts().issued, k.counts().pending()), (1, 0));
}

#[test]
fn console_receipt_is_one_observation_after_both_worker_settlements() {
    use aios_vijnanamaya::d5::{Deadline, Outcome, Reason, Source};
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let mut port = s.bind_console().unwrap();
    // The host console has no RX bytes. Drive the normal command path, then
    // use its real bounded TX adapter and the fresh sample supplied to it.
    let pair = step(&mut s, &mut k, "B00000008\n");
    assert_eq!(
        s.send_output(&mut k, &mut port, || 4, pair.as_bytes()),
        Ok(4)
    );
    let [q, grant, p, grant2, rp, rq, tx] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_eq!((q.trace, grant.trace), (rq.trace, rq.trace));
    assert_eq!((p.trace, grant2.trace), (rp.trace, rp.trace));
    assert_eq!((tx.trace, tx.secondary_trace), (rp.trace, rq.trace));
    assert_eq!(
        (tx.source, tx.reason, tx.outcome),
        (Source::Device, Reason::Transmit, Outcome::Transmitted)
    );
    assert_eq!(
        (grant.deadline, rq.deadline, tx.deadline),
        (Deadline::Tick(2), Deadline::Tick(2), Deadline::Tick(5))
    );
    assert_eq!(s.next_report(), None);
    let reply = step(&mut s, &mut k, "Q00000009\n");
    assert_eq!(
        s.send_output(&mut k, &mut port, || 1, reply.as_bytes()),
        Err(Error::Output)
    );
    let [_, _, worker, expired] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_eq!(worker.outcome, Outcome::Completed);
    assert_eq!((expired.trace, expired.secondary_trace), (worker.trace, 0));
    assert_eq!(
        (expired.reason, expired.outcome, expired.deadline),
        (Reason::Transmit, Outcome::Expired, Deadline::None)
    );
    assert_eq!((s.completed, s.failed, s.outstanding()), (3, 0, 0));
    assert_eq!(
        s.send_output(&mut k, &mut port, || panic!("no fresh sample"), &[]),
        Ok(2)
    );
    assert_eq!(s.next_report(), None);
    assert_eq!(s.observer_counts().0, Default::default());
}

#[test]
fn preemption_is_neither_a_processor_fault_nor_a_known_absolute_deadline() {
    use aios_vijnanamaya::d5::{Deadline, Outcome, Reason};
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000004\n");
    while s.next_report().is_some() {}
    assert!(step(&mut s, &mut k, "T00000005\n").contains("reason=preempted"));
    let [_, _, input, grant, overrun, healthy] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_eq!((grant.trace, input.trace), (overrun.trace, overrun.trace));
    assert_eq!(
        (overrun.reason, overrun.outcome, overrun.deadline),
        (Reason::Preempted, Outcome::Failed, Deadline::None)
    );
    assert_eq!(healthy.outcome, Outcome::Completed);
}

#[test]
fn completed_input_after_a_pause_is_used_once_on_a_fresh_pulse() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let mut port = s.bind_console().unwrap();
    let mut bytes = [0; aios_vijnanamaya::console_grant::RX_MAX];
    bytes[..10].copy_from_slice(b"B00000008\n");
    s.advance_sample(1).unwrap();
    s.held_input = Some((bytes, 10, k.counts().epoch));
    assert_eq!(s.pulse_console(&mut k, 6, &mut port, || 6), Ok(6));
    assert!(s.held_input.is_none());
    assert_eq!((s.seq, s.tick, k.counts().completed), (2, 6, 2));
    assert_eq!(s.pulse_console(&mut k, 7, &mut port, || panic!()), Ok(7));
    assert_eq!(
        (s.seq, k.counts().completed, k.counts().pending()),
        (2, 2, 0)
    );
}

#[test]
fn a_withheld_or_changed_epoch_cannot_revive_buffered_input() {
    for stop in [true, false] {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut port = s.bind_console().unwrap();
        let mut bytes = [0; aios_vijnanamaya::console_grant::RX_MAX];
        bytes[..10].copy_from_slice(b"Q00000008\n");
        s.held_input = Some((bytes, 10, k.counts().epoch + u32::from(!stop)));
        if stop {
            s.withheld(1).unwrap();
            assert!(s.held_input.is_none());
        }
        assert_eq!(s.pulse_console(&mut k, 2, &mut port, || panic!()), Ok(2));
        assert!(s.held_input.is_none());
        assert_eq!((s.seq, k.counts().issued), (0, 0));
    }
}

#[test]
fn hard_second_refusal_keeps_q_receipt_and_error_with_one_authorized_write() {
    use aios_vijnanamaya::d5::{Outcome, Reason};
    for expired in [false, true] {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut port = s.bind_console().unwrap();
        let mut bytes = [0; aios_vijnanamaya::console_grant::RX_MAX];
        bytes[..10].copy_from_slice(b"B0000002a\n");
        s.held_input = Some((bytes, 10, k.counts().epoch));
        // The final observation ID belongs to Q. P cannot even observe.
        s.attempt = u64::MAX - 1;
        let mut samples = 0;
        let result = s.pulse_console(&mut k, 2, &mut port, || {
            samples += 1;
            if expired {
                1
            } else {
                2
            }
        });
        assert_eq!(result, Err(Error::Evidence));
        assert_eq!((samples, s.seq, s.completed, s.outstanding()), (1, 1, 1, 0));
        assert_eq!((k.counts().issued, k.counts().pending()), (1, 0));
        let [q, grant, p, refused, settled, tx] =
            core::array::from_fn(|_| s.next_report().unwrap());
        assert_eq!(s.next_report(), None);
        assert_ne!(q.trace, 0);
        assert_eq!(
            (grant.trace, settled.trace, tx.trace),
            (q.trace, q.trace, q.trace)
        );
        assert_eq!(settled.outcome, Outcome::Completed);
        assert_eq!((p.trace, refused.trace, tx.secondary_trace), (0, 0, 0));
        assert_eq!(refused.reason, Reason::Refused);
        assert_eq!(tx.reason, Reason::Transmit);
        assert_eq!(
            tx.outcome,
            if expired {
                Outcome::Expired
            } else {
                Outcome::Transmitted
            }
        );
        let incident = s.last_delivery();
        assert_eq!(incident.epoch, k.counts().epoch);
        assert_eq!(incident.state, if expired { 2 } else { 3 });
        assert_eq!(
            incident.lanes[0],
            Settlement {
                trace: q.trace,
                generation: 1,
                outcome: 1
            }
        );
        assert_eq!(incident.lanes[1], Settlement::default());
        assert_eq!(
            s.pulse_console(&mut k, 3, &mut port, || panic!("repeated TX")),
            Ok(3)
        );
        assert_eq!(s.last_delivery(), incident);
        assert_eq!(k.counts().completed, 1);
    }
}

#[test]
fn interrupted_turn_never_sends_a_fragment_or_crosses_stop() {
    for stop in [false, true] {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut port = s.bind_console().unwrap();
        s.attempt = u64::MAX - 1;
        let mut bytes = "B00000007\n".bytes();
        let mut out = String::new();
        assert_eq!(
            s.pulse(&mut k, 1, || bytes.next(), &mut out),
            Err(Error::Evidence)
        );
        assert!(out.starts_with("REPLY lane=Q input=7 output=8 seq=1 "));
        assert_eq!(out.lines().count(), 1);
        let epoch = k.counts().epoch;
        if stop {
            k.test_close();
        } else {
            assert_eq!(out.pop(), Some('\n'));
        }
        // Simulate the hard domain error at the same return boundary.
        let result = s.finish_console(
            &mut k,
            &mut port,
            || panic!("unapproved submission"),
            out.as_bytes(),
            Err(Error::Supervisor),
        );
        assert_eq!(result, Err(Error::Supervisor));
        let d = s.last_delivery();
        assert_eq!((d.state, d.epoch), (1, epoch));
        assert_eq!((d.lanes[0].outcome, d.lanes[1].outcome), (1, 0));
    }
}

#[test]
fn formatter_disconnect_cannot_strand_the_other_receipt_or_skip_fault_handling() {
    use aios_vijnanamaya::d5::{Outcome, Reason};
    struct Disconnect(usize);
    impl Write for Disconnect {
        fn write_str(&mut self, _: &str) -> core::fmt::Result {
            self.0 += 1;
            match self.0 {
                1 => Ok(()),
                2 => Err(core::fmt::Error),
                _ => panic!("writer called after failure"),
            }
        }
    }
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    step(&mut s, &mut k, "B00000001\n");
    while s.next_report().is_some() {}
    let mut bytes = "T00000005\n".bytes();
    assert_eq!(
        s.pulse(&mut k, 2, || bytes.next(), &mut Disconnect(0)),
        Err(Error::Output)
    );
    assert_eq!((s.failed, s.completed, k.counts().pending()), (1, 3, 0));
    assert_eq!(k.pending_len(CLIENT), 0);
    let [q, _, p, _, rp, rq, tx] = core::array::from_fn(|_| s.next_report().unwrap());
    assert_eq!((rp.trace, rq.trace), (p.trace, q.trace));
    assert_eq!(
        (rp.outcome, rq.outcome),
        (Outcome::Failed, Outcome::Completed)
    );
    assert_eq!((tx.trace, tx.secondary_trace), (p.trace, q.trace));
    assert_eq!((tx.reason, tx.outcome), (Reason::Output, Outcome::Failed));
    let d = s.last_delivery();
    assert_eq!(d.state, 1);
    assert_eq!((d.lanes[0].trace, d.lanes[1].trace), (q.trace, p.trace));
    assert_eq!((d.lanes[0].outcome, d.lanes[1].outcome), (1, 2));
    assert_eq!(step(&mut s, &mut k, "P00000007\n"), "UNAVAILABLE\n");
    assert!(step(&mut s, &mut k, "Q00000007\n").starts_with("REPLY lane=Q"));
    assert_eq!(s.last_delivery(), d);
}

#[test]
fn failed_delivery_survives_telemetry_overflow_and_later_success() {
    let mut k = Kernel::new();
    let mut s = Service::start(&mut k).unwrap();
    let mut port = s.bind_console().unwrap();
    for _ in 0..2 {
        step(&mut s, &mut k, "B00000002\n");
    }
    let pair = step(&mut s, &mut k, "B00000003\n");
    assert_eq!(
        s.send_output(&mut k, &mut port, || 1, pair.as_bytes()),
        Err(Error::Output)
    );
    assert!(s.observer_counts().0.overflow > 0);
    let d = s.last_delivery();
    assert_eq!(d.state, 2);
    let [q, p] = d.lanes;
    assert_ne!(q.trace, p.trace);
    assert_eq!((q.outcome, p.outcome), (1, 1));
    for (line, lane) in pair.lines().zip([p, q]) {
        assert!(line.contains(&format!(" sent={} ", lane.trace)));
    }
    let reply = step(&mut s, &mut k, "Q00000009\n");
    assert_eq!(
        s.send_output(&mut k, &mut port, || 4, reply.as_bytes()),
        Ok(4)
    );
    assert_eq!(s.last_delivery(), d);
}

#[test]
fn later_stop_or_revocation_preserves_the_settled_identity_without_a_receipt() {
    for stop in [true, false] {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut port = s.bind_console().unwrap();
        let initial = step(&mut s, &mut k, "P00000001\n");
        assert_eq!(
            s.send_output(&mut k, &mut port, || 0, initial.as_bytes()),
            Err(Error::Output)
        );
        let prior = s.last_delivery();
        let reply = step(&mut s, &mut k, "P00000001\n");
        let epoch = k.counts().epoch;
        if stop {
            k.test_close();
        } else {
            let (caller, cap) = s.b.caller(CLIENT).unwrap();
            assert!(k.revoke_capability(caller, cap));
        }
        assert_eq!(
            s.finish_console(
                &mut k,
                &mut port,
                || {
                    assert!(!stop);
                    2
                },
                reply.as_bytes(),
                Ok(())
            ),
            Err(Error::Output)
        );
        let d = s.last_delivery();
        let [q, p] = d.lanes;
        assert_eq!(q, Settlement::default());
        assert_ne!(p.trace, prior.lanes[1].trace);
        assert!(reply.contains(&format!(" sent={} ", p.trace)));
        assert_eq!(
            (d.epoch, d.state, p.outcome),
            (epoch, if stop { 1 } else { 2 }, 1)
        );
        assert_eq!((k.counts().completed, k.counts().pending()), (2, 0));
    }
}
