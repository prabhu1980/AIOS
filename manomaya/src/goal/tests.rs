use super::*;

const CASE: Key = Key {
    owner: EntityId(11),
    scope: EffectScope {
        subject_generation: 2,
        target: EntityId(12),
        target_generation: 5,
        expires_at: 100,
    },
    source: EntityId(17),
    source_generation: 3,
    goal_id: 91,
    request_id: 24,
    attempt: 1,
};

fn direct(tick: u64, finding: Finding) -> Sample {
    Sample {
        seq: tick,
        tick,
        evidence: Evidence::Direct,
        finding,
    }
}

fn proposed(key: Key, first: Finding, next: Finding) -> Goal {
    let mut g = Goal::new(key, 1).unwrap();
    assert_eq!(g.observe(key, direct(1, first), 1), Ok(Phase::Recheck));
    assert!(g.proposal().is_none());
    assert_eq!(g.observe(key, direct(2, next), 2), Ok(Phase::Proposed));
    g
}

fn round() -> Goal {
    proposed(
        CASE,
        Finding::sound(Some(48), 40, 3),
        Finding::sound(Some(42), 40, 3),
    )
}

#[test]
fn both_skills_follow_the_same_disconnected_expiry_and_reconciliation_trace() {
    let cases = [
        (
            CASE,
            Finding::sound(None, 40, 3),
            Finding::sound(Some(47), 40, 3),
        ),
        (
            Key {
                request_id: 71,
                source: EntityId(60),
                ..CASE
            },
            Finding::job(71, None),
            Finding::job(71, Some(71)),
        ),
    ];
    for (key, missing, positive) in cases {
        let mut g = Goal::new(key, 1).unwrap();
        let mut destination = None;
        let trace = [
            g.observe(key, direct(1, missing), 1).unwrap(),
            g.observe(key, direct(2, positive), 2).unwrap(),
            g.observe(key, direct(3, positive), 3).unwrap(),
            g.issue(4, |record| {
                destination = Some(*record);
                Submission::Issued
            })
            .unwrap(),
            g.advance(100).unwrap(),
            g.readback(None, 101).unwrap(),
            g.readback(destination, 102).unwrap(),
        ];
        assert_eq!(
            trace,
            [
                Phase::Recheck,
                Phase::Recheck,
                Phase::Proposed,
                Phase::Issued,
                Phase::Unresolved,
                Phase::Unresolved,
                Phase::Reconciled
            ]
        );
        assert_eq!(g.issue(103, |_| panic!()), Err(Error::WrongPhase));
    }
}

#[test]
fn fresh_sound_pair_records_one_case_and_needs_destination_confirmation() {
    let mut g = round();
    let p = g.proposal().unwrap();
    assert_eq!(p.first.finding, Finding::Candidate(3));
    let mut destination = None;
    let submitted = g.issue(3, |record| {
        // A fixed external grant witness for the fixture, scoped to one write.
        assert_eq!(record.key, CASE);
        assert_eq!(destination.replace(*record), None);
        Submission::Issued
    });
    assert_eq!(submitted, Ok(Phase::Issued));
    assert_eq!(g.receipt(p, 4), Ok(Phase::Completed));
    assert_eq!(g.receipt(p, 4), Err(Error::WrongPhase));
    assert_eq!(g.readback(destination, 5), Ok(Phase::Verified));
    assert_eq!(g.readback(destination, 5), Err(Error::WrongPhase));
    assert_eq!(g.issue(6, |_| panic!()), Err(Error::WrongPhase));
    assert_eq!(g.stop(), Phase::Verified);
}

#[test]
fn two_restarted_jobs_complete_in_reverse_and_never_settle_each_other() {
    let mut records = [None; 2];
    let mut jobs = [71, 72].map(|run| {
        let key = Key {
            request_id: run,
            source: EntityId(60),
            ..CASE
        };
        let finding = Finding::job(run, Some(run));
        let mut g = proposed(key, finding, finding);
        let phase = g.issue(3, |p| {
            records[(run - 71) as usize] = Some(*p);
            Submission::Issued
        });
        assert_eq!(phase, Ok(Phase::Issued));
        g
    });
    let [a, b] = records.map(Option::unwrap);
    assert_eq!(Finding::job(71, Some(72)), Finding::Unknown);
    assert_eq!(jobs[0].receipt(b, 4), Err(Error::Mismatch));
    assert_eq!(jobs[0].phase(), Phase::Issued);
    assert_eq!(jobs[1].receipt(b, 4), Ok(Phase::Completed));
    assert_eq!(jobs[1].readback(Some(a), 4), Err(Error::Mismatch));
    assert_eq!(jobs[1].readback(records[1], 4), Ok(Phase::Verified));
    // Worker replaced after the save, before acknowledgement. No retry.
    assert_eq!(jobs[0].readback(None, 5), Ok(Phase::Unresolved));
    assert_eq!(jobs[0].issue(5, |_| panic!()), Err(Error::WrongPhase));
    assert_eq!(jobs[0].readback(records[0], 6), Ok(Phase::Reconciled));
    assert_eq!(jobs[0].receipt(a, 7), Err(Error::WrongPhase));
}

#[test]
fn stale_or_foreign_evidence_cannot_fill_a_missing_device_read() {
    let mut g = Goal::new(CASE, 1).unwrap();
    let change = Finding::sound(Some(52), 40, 3);
    let first = direct(1, change);
    assert_eq!(g.observe(CASE, first, 2), Ok(Phase::Recheck));
    for other in [
        Key {
            source: EntityId(18),
            ..CASE
        },
        Key {
            source_generation: 4,
            ..CASE
        },
    ] {
        assert_eq!(g.observe(other, direct(3, change), 3), Err(Error::Mismatch));
    }
    for old in [
        first,
        direct(2, change),
        Sample {
            seq: 1,
            ..direct(3, change)
        },
        direct(9, change),
    ] {
        assert_eq!(g.observe(CASE, old, 3), Err(Error::Stale));
    }
    assert_eq!(g.samples(), &[Some(first), None, None]);
    assert_eq!(g.advance(2), Err(Error::Clock));
    assert_eq!(g.advance(100), Ok(Phase::Expired));
    assert_eq!(g.issue(100, |_| panic!()), Err(Error::WrongPhase));
}

#[test]
fn advice_and_missing_or_conflicting_measurements_have_a_finite_budget() {
    let mut g = Goal::new(CASE, 1).unwrap();
    let reading = Finding::sound(Some(41), 40, 1);
    let advice = Sample {
        evidence: Evidence::Inferred,
        ..direct(1, reading)
    };
    assert_eq!(g.observe(CASE, advice, 1), Ok(Phase::Recheck));
    assert_eq!(g.observe(CASE, direct(2, reading), 2), Ok(Phase::Recheck));
    let different_mode = Finding::sound(Some(41), 40, 2);
    assert_eq!(
        g.observe(CASE, direct(3, different_mode), 3),
        Ok(Phase::Inconclusive)
    );
    assert_eq!(
        g.observe(CASE, direct(4, different_mode), 4),
        Err(Error::WrongPhase)
    );
    assert!(g.proposal().is_none());
    let mut g = Goal::new(CASE, 1).unwrap();
    let missing = Finding::sound(None, 40, 1);
    assert_eq!(g.observe(CASE, direct(1, missing), 1), Ok(Phase::Recheck));
    let normal = Finding::sound(Some(40), 40, 1);
    assert_eq!(g.observe(CASE, direct(2, normal), 2), Ok(Phase::Recheck));
    assert_eq!(g.observe(CASE, direct(3, normal), 3), Ok(Phase::NoAction));
    assert_eq!(g.issue(4, |_| panic!()), Err(Error::WrongPhase));
}

#[test]
fn receipt_and_readback_bind_every_identity_and_both_samples() {
    let mut g = round();
    let p = g.proposal().unwrap();
    assert_eq!(g.issue(3, |_| Submission::Issued), Ok(Phase::Issued));
    let mut wrong = [p; 10];
    wrong[0].key.goal_id += 1;
    wrong[1].key.request_id += 1;
    wrong[2].key.attempt += 1;
    wrong[3].key.owner = EntityId(99);
    wrong[4].key.scope.subject_generation += 1;
    wrong[5].key.scope.target = EntityId(99);
    wrong[6].key.scope.target_generation += 1;
    wrong[7].key.source_generation += 1;
    wrong[8].key.source = EntityId(99);
    wrong[9].key.scope.expires_at += 1;
    for other in wrong {
        assert_eq!(g.receipt(other, 4), Err(Error::Mismatch));
        assert_eq!(g.readback(Some(other), 4), Err(Error::Mismatch));
        assert_eq!(g.phase(), Phase::Issued);
    }
    let mut changed = p;
    changed.first.seq += 1;
    assert_eq!(g.receipt(changed, 4), Err(Error::Mismatch));
    assert_eq!(g.receipt(p, 5), Ok(Phase::Completed));
    changed = p;
    changed.second.finding = Finding::Candidate(0);
    assert_eq!(g.readback(Some(changed), 6), Ok(Phase::Unresolved));
    assert_eq!(g.readback(Some(p), 7), Ok(Phase::Reconciled));
}

#[test]
fn cancellation_revocation_staleness_and_expiry_guard_the_issue_boundary() {
    let mut stopped = round();
    assert_eq!(stopped.stop(), Phase::Stopped);
    assert_eq!(stopped.issue(3, |_| panic!()), Err(Error::WrongPhase));
    let mut denied = round();
    assert_eq!(denied.issue(3, |_| Submission::Denied), Ok(Phase::Denied));
    assert_eq!(denied.issue(4, |_| panic!()), Err(Error::WrongPhase));
    let mut stale = round();
    assert_eq!(stale.issue(66, |_| panic!()), Err(Error::Stale));
    let mut expired = round();
    assert_eq!(expired.issue(100, |_| panic!()), Err(Error::WrongPhase));
    assert_eq!(expired.phase(), Phase::Expired);
    for outcome in [Submission::Issued, Submission::Uncertain] {
        let mut g = round();
        let p = g.proposal();
        g.issue(65, |_| outcome).unwrap();
        assert_eq!(g.stop(), Phase::Unresolved);
        assert_eq!(g.advance(100), Ok(Phase::Unresolved));
        assert_eq!(g.issue(101, |_| panic!()), Err(Error::WrongPhase));
        assert_eq!(g.readback(p, 102), Ok(Phase::Reconciled));
    }
}
