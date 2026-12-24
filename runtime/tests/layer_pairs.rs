//! Pairwise 3.5R checks. Each test exercises the public layer contracts.
#![forbid(unsafe_code)]

use core::num::NonZeroU32;

use aios_contracts::{
    CadenceBand, DiscernmentVerdict, EffectorKind, EntityId, EpistemicSource, FlowMeta, IpcMessage,
    IpcOp, RingError, SensoryChannel, SensoryEvent, Vritti,
};
use aios_kernel::Kernel;
use aios_manomaya::{IntentProposal, ManasEngine, MemoryError, SamkalpaOutcome};
use aios_vijnanamaya::{buddhi::FlowError, pramana::PramanaError, BuddhiEngine};

#[test]
fn j1_l1_l2_rejected_ipc_refunds_the_only_credit_and_delivery_spends_it() {
    let mut kernel = Kernel::new();
    let mut gate = BuddhiEngine::new(kernel.mint_vitality().unwrap());
    let (_, capability) = gate.admit(&mut kernel, EntityId::CORE, 1).unwrap();
    gate.admit(&mut kernel, EntityId::SAMPLE, 1).unwrap();
    let message = |to| IpcMessage {
        capability,
        from: EntityId::CORE,
        to,
        op: IpcOp::Ping,
        flow: FlowMeta::new(CadenceBand::Vital, 0, EntityId::CORE),
        stream: None,
        word: 108,
    };
    let cost = NonZeroU32::MIN;
    assert_eq!(
        gate.spanda_send(&mut kernel, message(EntityId(999)), cost),
        Err(FlowError::Ring(RingError::Invalid))
    );
    // No refill. This delivery needs the refunded credit.
    let trace = gate
        .spanda_send(&mut kernel, message(EntityId::SAMPLE), cost)
        .unwrap();
    assert_eq!(
        gate.spanda_send(&mut kernel, message(EntityId::SAMPLE), cost),
        Err(FlowError::Vital(PramanaError::Starved))
    );
    assert_eq!(kernel.pending_len(EntityId::SAMPLE), 1);
    let delivered = gate.spanda_recv(&mut kernel, EntityId::SAMPLE).unwrap();
    assert_eq!(delivered.flow.trace_id, trace);
    assert_eq!(delivered.flow.source_entity, EntityId::CORE);
    assert_eq!(delivered.word, 108);
    assert_eq!(kernel.pending_len(EntityId::SAMPLE), 0);
}

#[test]
fn j2_l1_l3_recycled_stream_cannot_restore_a_retired_checkpoint() {
    // The fixture passes an L1 stream generation to L3 directly for this pair.
    let mut kernel = Kernel::new();
    let authority = kernel.mint_vitality().unwrap();
    let owner = EntityId::SAMPLE;
    let (writer, _) = kernel.admit(authority, owner).unwrap();
    let (reader, _) = kernel.admit(authority, EntityId::CORE).unwrap();
    let frame = kernel.alloc_stream(writer).unwrap();
    kernel.stream_write(writer, frame, b"frame-one").unwrap();
    let grant = kernel
        .grant_stream_read(writer, frame, EntityId::CORE)
        .unwrap();
    let mut mind = ManasEngine::new();
    let key = u64::from(frame.slot);
    let bytes = kernel.stream_read(reader, grant).unwrap();
    mind.memory_mut()
        .write_service_state(key, owner, frame.generation, 1, bytes)
        .unwrap();
    let checkpoint = mind
        .memory()
        .read_service_state(key, frame.generation, 1)
        .unwrap();
    assert_eq!(checkpoint.0, b"frame-one");

    assert!(kernel.revoke_entity(authority, owner));
    let (new_writer, _) = kernel.admit(authority, owner).unwrap();
    let next = kernel.alloc_stream(new_writer).unwrap();
    assert_eq!(next.slot, frame.slot);
    assert_ne!(next.generation, frame.generation);
    assert!(kernel.stream_read(reader, grant).is_err());
    assert_eq!(
        mind.memory().read_service_state(key, next.generation, 2),
        Err(MemoryError::StaleOrCorrupt)
    );
    mind.forget_entity(owner);
    assert_eq!(
        mind.memory().read_service_state(key, frame.generation, 2),
        Err(MemoryError::Missing)
    );
}

#[test]
fn j3_l2_l3_real_gate_defers_speculative_write_and_clears_direct_observation() {
    // L1 supplies the admission fixture only. All decisions below are L2 and L3.
    let mut kernel = Kernel::new();
    let mut gate = BuddhiEngine::new(kernel.mint_vitality().unwrap());
    gate.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
    let mut mind = ManasEngine::new();
    let mut decide = |trace_id, epistemic| {
        let percept = mind
            .perceive_event(&SensoryEvent {
                channel: SensoryChannel::Caksus,
                source_entity: EntityId::SAMPLE,
                band: CadenceBand::Intelligence,
                trace_id,
                word: 42,
                tick: trace_id,
                epistemic,
                well_formed: true,
            })
            .unwrap();
        assert_eq!(mind.step(false, false).focused.unwrap().trace_id, trace_id);
        mind.propose_and_discern(
            &gate,
            IntentProposal {
                entity: percept.source_entity,
                effector: EffectorKind::Pani,
                band: percept.band,
                vritti: percept.vritti,
                source: percept.epistemic,
                risk_override: None,
                cost: 1,
                trace_id: percept.trace_id,
                word: percept.word,
            },
        )
    };
    assert_eq!(
        decide(1, EpistemicSource::Unverified),
        SamkalpaOutcome::Deferred
    );
    let SamkalpaOutcome::Cleared(intent) = decide(2, EpistemicSource::Pratyaksha) else {
        panic!("a directly observed write should clear the live gate");
    };
    assert_eq!(intent.verdict(), DiscernmentVerdict::Approve);
    assert_eq!(intent.proposal().vritti, Vritti::Pramana);
    assert_eq!(intent.proposal().trace_id, 2);
}
