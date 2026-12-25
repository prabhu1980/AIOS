//! Host-only 3.9a. The job reports, ticks and UART registers are fixtures.
//! Admission, IPC, scope, one-use console grants, staging, pin settlement
//! and the L4 reference transport are the real implementations. No durability.
#![forbid(unsafe_code)]

use aios_contracts::{
    device::{submit_authorized, Backend, DeviceError, DeviceKind, DeviceOp, EndpointRef},
    CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp,
};
use aios_kernel::{
    frames::{Failure, StageBuffer},
    Kernel,
};
use aios_manomaya::{
    goal::{Error, Finding, Goal, Key, Phase, Proposal, Sample, Submission},
    EffectScope, Evidence,
};
use aios_pranamaya::{Serial, SerialRegisters};
use aios_vijnanamaya::{
    console_grant::{RX_MAX, TX_MAX},
    ids, BuddhiEngine,
};
use core::{cell::RefCell, num::NonZeroU32};

struct Registers<'a>(&'a RefCell<Vec<String>>);
impl SerialRegisters for Registers<'_> {
    fn receive(&mut self) -> Option<u8> {
        panic!("unexpected RX")
    }
    fn transmit(&mut self, text: &str) -> bool {
        self.0.borrow_mut().push(text.to_owned());
        true
    }
}

// Fixture-only record format for a pair of matching direct observations.
fn encode(p: &Proposal) -> String {
    let k = p.key;
    let Finding::Candidate(job) = p.first.finding else {
        panic!()
    };
    assert_eq!(p.second.finding, p.first.finding);
    assert_eq!([p.first.evidence, p.second.evidence], [Evidence::Direct; 2]);
    [
        k.owner.0,
        k.scope.subject_generation,
        k.source.0,
        k.source_generation,
        k.scope.target.0,
        k.scope.target_generation,
        k.scope.expires_at,
        k.goal_id,
        k.request_id,
        u64::from(k.attempt),
        p.first.seq,
        p.first.tick,
        p.second.seq,
        p.second.tick,
        job,
    ]
    .map(|n| n.to_string())
    .join(",")
}

// Read only the actual sink bytes. No proposal or delivery receipt is passed in.
fn decode(text: &str) -> Proposal {
    let [owner,subject_generation,source,source_generation,target,target_generation,
        expires_at,goal_id,request_id,attempt,seq1,tick1,seq2,tick2,job]: [u64;15] =
        text.split(',').map(|s| s.parse().unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let sample = |seq, tick| Sample {
        seq,
        tick,
        evidence: Evidence::Direct,
        finding: Finding::Candidate(job),
    };
    Proposal {
        key: Key {
            owner: EntityId(owner),
            source: EntityId(source),
            source_generation,
            scope: EffectScope {
                subject_generation,
                target: EntityId(target),
                target_generation,
                expires_at,
            },
            goal_id,
            request_id,
            attempt: attempt.try_into().unwrap(),
        },
        first: sample(seq1, tick1),
        second: sample(seq2, tick2),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Deliver,
    Expire,
    Revoke,
    Stop,
}

#[test]
fn live_grants_gate_two_job_records_and_reconcile_only_the_original_effect() {
    for case in [Case::Deliver, Case::Expire, Case::Revoke, Case::Stop] {
        let mut k = Kernel::new();
        let authority = k.mint_vitality().unwrap();
        let mut b = BuddhiEngine::new(authority);
        let (owner, source) = (EntityId(800), EntityId(801));
        let (caller, cap) = b.admit(&mut k, owner, 8).unwrap();
        let (_, sender) = b.admit(&mut k, source, 8).unwrap();
        let right = k
            .delegate_staging(authority, caller, cap, RX_MAX, TX_MAX)
            .unwrap();
        let ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        assert!(matches!(
            b.console_policy(owner).bind(EndpointRef {
                backend: Backend::Simulation,
                ..ep
            }),
            Err(DeviceError::Denied)
        ));
        let mut grants = b.console_policy(owner).bind(ep).unwrap();
        let wire = RefCell::new(Vec::new());
        let mut serial = Serial::attach(ep, owner, cap.generation, Registers(&wire)).unwrap();
        let mut goals = Vec::new();
        for request_id in 1..=2 {
            let now = request_id * 3;
            let job = 70 + request_id;
            let key = Key {
                owner,
                source,
                source_generation: sender.generation,
                scope: EffectScope {
                    subject_generation: cap.generation,
                    target: ep.id,
                    target_generation: ep.generation,
                    expires_at: 20,
                },
                goal_id: now,
                request_id,
                attempt: 1,
            };
            let mut goal = Goal::new(key, now - 2).unwrap();
            for tick in [now - 2, now - 1] {
                let msg = IpcMessage {
                    capability: sender,
                    from: source,
                    to: owner,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 0, source),
                    stream: None,
                    word: job,
                };
                let seq = b.spanda_send(&mut k, msg, NonZeroU32::MIN).unwrap();
                let delivered = b.spanda_recv(&mut k, owner).unwrap();
                assert_eq!(
                    (delivered.flow.trace_id, delivered.flow.source_entity),
                    (seq, source)
                );
                let sample = Sample {
                    seq,
                    tick,
                    evidence: Evidence::Direct,
                    finding: Finding::job(job, Some(delivered.word)),
                };
                goal.observe(key, sample, tick).unwrap();
            }
            let proposal = goal.proposal().unwrap();
            let mut receipt = None;
            let issued = goal
                .issue(now, |record| {
                    assert_eq!(record.key, key);
                    let payload = encode(record);
                    let bytes = payload.as_bytes();
                    assert_eq!(
                        b.console_policy(source).issue(
                            &mut grants,
                            ep,
                            DeviceOp::Write,
                            now,
                            bytes
                        ),
                        Err(DeviceError::Denied)
                    );
                    let (req, approved) = b
                        .console_policy(owner)
                        .issue(&mut grants, ep, DeviceOp::Write, now, bytes)
                        .unwrap();
                    assert_eq!(
                        (req.request_id, req.intent_id, req.attempt),
                        (key.request_id, key.goal_id, key.attempt)
                    );
                    assert_eq!(
                        (req.subject, req.subject_generation, req.endpoint),
                        (owner, cap.generation, ep)
                    );
                    match case {
                        Case::Revoke => assert!(k.revoke_capability(caller, cap)),
                        Case::Stop => k.test_close(),
                        _ => {}
                    }
                    let at = if case == Case::Expire {
                        req.deadline
                    } else {
                        now
                    };
                    let result =
                        k.staging_port()
                            .transfer(&right, StageBuffer::Transmit(bytes), |buf| {
                                let StageBuffer::Transmit(staged) = buf else {
                                    panic!()
                                };
                                let got = submit_authorized(
                                    &mut serial,
                                    &req,
                                    &mut staged.to_vec(),
                                    at,
                                    approved,
                                )?;
                                receipt = Some(got);
                                Ok(got.bytes)
                            });
                    match (case, result) {
                        (Case::Deliver, Ok(Ok(n))) => {
                            assert_eq!(n, bytes.len());
                            assert_eq!(receipt, Some(req.receipt(n, now).unwrap()));
                            Submission::Issued
                        }
                        (Case::Expire, Ok(Err(DeviceError::Expired)))
                        | (Case::Revoke, Err(Failure::Stale))
                        | (Case::Stop, Err(Failure::Denied)) => Submission::Denied,
                        _ => panic!("unexpected transfer outcome: {result:?}"),
                    }
                })
                .unwrap();
            assert_eq!(
                (k.pinned(), k.frames_in_use(), k.pending_len(owner)),
                (0, 0, 0)
            );
            if case != Case::Deliver {
                assert_eq!(issued, Phase::Denied);
                assert!(receipt.is_none() && wire.borrow().is_empty());
                assert_eq!(goal.issue(now, |_| panic!()), Err(Error::WrongPhase));
                break;
            }
            assert_eq!(issued, Phase::Issued);
            if request_id == 1 {
                // Discard the acknowledgement after delivery. Reconcile by original identity.
                assert_eq!(goal.readback(None, now), Ok(Phase::Unresolved));
            } else {
                assert_eq!(goal.receipt(proposal, now), Ok(Phase::Completed));
            }
            goals.push(goal);
        }
        if case == Case::Deliver {
            let records = wire.borrow();
            assert_eq!(records.len(), 2);
            let (old, new) = (decode(&records[0]), decode(&records[1]));
            assert_eq!(goals[1].readback(Some(old), 7), Err(Error::Mismatch));
            assert_eq!(goals[1].phase(), Phase::Completed);
            assert_eq!(goals[1].readback(Some(new), 7), Ok(Phase::Verified));
            assert_eq!(goals[0].readback(Some(new), 8), Err(Error::Mismatch));
            assert_eq!(goals[0].readback(Some(old), 8), Ok(Phase::Reconciled));
            assert_eq!(goals[0].issue(9, |_| panic!()), Err(Error::WrongPhase));
        }
    }
}
