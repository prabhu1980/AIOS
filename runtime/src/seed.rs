//! Cycle 2 seed loop: L1 first breath, then the Vijñānamaya vital proofs.

use aios_contracts::{
    CadenceBand, CapabilityHandle, EntityId, FlowMeta, Health, IpcMessage, IpcOp, SignalHandle,
    SignalKind,
};

use crate::console;
use crate::platform::Platform;
use crate::sample::SampleEntity;
use crate::storage::MemoryStore;
use crate::supervisor::Supervisor;

/// Kernel-facing services the seed loop needs.
pub use aios_vijnanamaya::VitalKernel as SeedKernel;

/// Runs the Cycle 1 seed loop. Returns true when every step succeeds.
///
/// `store` is the runtime-owned outer-sheath seed record. It outlives this call.
pub fn run_seed_loop<P: Platform, K: SeedKernel>(
    platform: &mut P,
    kernel: &mut K,
    store: &mut MemoryStore,
) -> bool {
    console::banner(platform);
    platform.writeln("stillness: armed");
    platform.writeln("cadence rings: reflex vital intelligence background");

    let Some(authority) = kernel.mint_vitality() else {
        return fail(platform, "vitality authority missing");
    };
    let (core, core_cap) = match kernel.admit(authority, EntityId::CORE) {
        Some(admitted) => admitted,
        None => return fail(platform, "capability grant failed"),
    };
    let (sample_caller, sample_cap) = match kernel.admit(authority, EntityId::SAMPLE) {
        Some(admitted) => admitted,
        None => return fail(platform, "capability grant failed"),
    };
    if kernel
        .ipc_send(
            core,
            ipc(
                core_cap,
                EntityId::CORE,
                EntityId::SAMPLE,
                CadenceBand::Intelligence,
                IpcOp::Ping,
                1,
                None,
            ),
        )
        .is_err()
    {
        return fail(platform, "ipc ping failed");
    }
    let ping = match kernel.ipc_recv(sample_caller, sample_cap) {
        Ok(signal) => signal,
        Err(_) => return fail(platform, "ipc ping recv failed"),
    };
    if ping.kind != SignalKind::Ipc(IpcOp::Ping) {
        return fail(platform, "ipc ping mismatch");
    }
    if ping.flow.cadence_band != CadenceBand::Intelligence {
        return fail(platform, "ipc band mismatch");
    }
    if kernel
        .ipc_send(
            sample_caller,
            ipc(
                sample_cap,
                EntityId::SAMPLE,
                EntityId::CORE,
                CadenceBand::Intelligence,
                IpcOp::Pong,
                1,
                None,
            ),
        )
        .is_err()
    {
        return fail(platform, "ipc pong failed");
    }
    let pong = match kernel.ipc_recv(core, core_cap) {
        Ok(signal) => signal,
        Err(_) => return fail(platform, "ipc pong recv failed"),
    };
    if pong.kind != SignalKind::Ipc(IpcOp::Pong) {
        return fail(platform, "ipc pong mismatch");
    }
    platform.writeln("IPC round-trip ok");

    let stream = match kernel.alloc_stream(sample_caller) {
        Some(handle) => handle,
        None => return fail(platform, "stream alloc failed"),
    };
    if kernel
        .stream_write(sample_caller, stream, b"zero-copy-seed")
        .is_err()
    {
        return fail(platform, "stream write failed");
    }
    let core_read = match kernel.grant_stream_read(sample_caller, stream, EntityId::CORE) {
        Some(handle) => handle,
        None => return fail(platform, "stream grant failed"),
    };
    if kernel
        .ipc_send(
            sample_caller,
            ipc(
                sample_cap,
                EntityId::SAMPLE,
                EntityId::CORE,
                CadenceBand::Intelligence,
                IpcOp::PublishIntrospection,
                0,
                Some(core_read),
            ),
        )
        .is_err()
    {
        return fail(platform, "stream signal failed");
    }
    let ready = match kernel.ipc_recv(core, core_cap) {
        Ok(signal) => signal,
        Err(_) => return fail(platform, "stream signal recv failed"),
    };
    let Some(handle) = ready.stream else {
        return fail(platform, "stream handle missing");
    };
    // CORE reads the shared buffer under CORE's own read grant.
    let view = match kernel.stream_read(core, handle) {
        Ok(bytes) => bytes,
        Err(_) => return fail(platform, "stream read failed"),
    };
    if view != b"zero-copy-seed" {
        return fail(platform, "stream payload mismatch");
    }
    platform.writeln("stream buffer zero-copy ok");

    let mut sample = SampleEntity::new();
    let report = sample.report();
    if report.health != Health::Healthy || report.purpose.as_str() != "cycle1-sample" {
        return fail(platform, "introspection unhealthy");
    }
    platform.writeln("introspection published");

    if !store.put(b"user-durable:cycle1") {
        return fail(platform, "persist failed");
    }
    if store.get() != b"user-durable:cycle1" {
        return fail(platform, "persist readback failed");
    }
    platform.writeln("user record persisted");

    sample.inject_fault();
    platform.writeln("fault injected");
    if sample.report().health != Health::Failed {
        return fail(platform, "fault not visible");
    }
    platform.writeln("supervisor detected fault");

    let mut supervisor = Supervisor::new();
    if !supervisor.heal(&mut sample) {
        return fail(platform, "recovery failed");
    }
    platform.writeln("recovery restart");
    if sample.report().health != Health::Healthy {
        return fail(platform, "verify failed");
    }
    platform.writeln("health verified");
    console::calm_status(platform);

    if !run_cycle2(
        platform,
        kernel,
        authority,
        core,
        core_cap,
        sample_caller,
        sample_cap,
    ) {
        return false;
    }

    if !crate::manas_loop::run_manomaya_loop(platform, kernel, authority) {
        return false;
    }

    platform.writeln("stillness: enter");
    let _ = platform.ticks();
    true
}

struct ConsoleAdapter<'a, P: Platform> {
    platform: &'a mut P,
}

impl<P: Platform> aios_vijnanamaya::buddhi::BuddhiConsole for ConsoleAdapter<'_, P> {
    fn writeln(&mut self, text: &str) {
        self.platform.writeln(text);
    }
}

fn run_cycle2<P: Platform, K: SeedKernel>(
    platform: &mut P,
    kernel: &mut K,
    authority: K::Authority,
    core: K::Caller,
    core_cap: CapabilityHandle,
    sample: K::Caller,
    sample_cap: CapabilityHandle,
) -> bool {
    let mut console = ConsoleAdapter { platform };
    // Deterministic vital clock. Hardware TSC stays on the platform seam.
    let mut clock = aios_vijnanamaya::kala::StepClock::new(1);
    aios_vijnanamaya::run_buddhi_loop(
        &mut console,
        kernel,
        &mut clock,
        aios_vijnanamaya::buddhi::BoundCallers {
            authority,
            core,
            core_cap,
            sample,
            sample_cap,
        },
    )
}

fn ipc(
    capability: CapabilityHandle,
    from: EntityId,
    to: EntityId,
    band: CadenceBand,
    op: IpcOp,
    word: u64,
    stream: Option<SignalHandle>,
) -> IpcMessage {
    IpcMessage {
        capability,
        from,
        to,
        op,
        flow: FlowMeta::new(band, word, from),
        stream,
        word,
    }
}

fn fail<P: Platform>(platform: &mut P, reason: &str) -> bool {
    platform.write("seed loop failed: ");
    platform.writeln(reason);
    false
}

#[cfg(test)]
mod tests {
    use super::run_seed_loop;
    use crate::platform::Platform;
    use aios_contracts::{
        CapabilityHandle, EntityId, RingError, Signal, SignalHandle, StreamError,
    };
    use aios_vijnanamaya::VitalKernel;

    struct FakePlatform {
        log: std::string::String,
    }

    impl Platform for FakePlatform {
        fn write(&mut self, text: &str) {
            self.log.push_str(text);
        }
        fn ticks(&self) -> u64 {
            1
        }
        fn arch_name(&self) -> &'static str {
            "host"
        }
    }

    struct FakeKernel {
        inner: FakeInner,
        admitter: aios_kernel::Kernel,
    }

    struct FakeInner {
        queue: [Option<Signal>; 8],
        qlen: usize,
        stream: [u8; 32],
        stream_len: usize,
    }

    impl VitalKernel for FakeKernel {
        type Caller = aios_kernel::CallerContext;
        type Authority = aios_kernel::VitalityAuthority;

        fn caller_entity(caller: Self::Caller) -> EntityId {
            caller.entity()
        }
        fn caller_is_live(&self, caller: Self::Caller) -> bool {
            self.admitter.caller_is_live(caller)
        }
        fn mint_vitality(&mut self) -> Option<Self::Authority> {
            self.admitter.mint_vitality()
        }
        fn admit(
            &mut self,
            authority: Self::Authority,
            entity: EntityId,
        ) -> Option<(Self::Caller, CapabilityHandle)> {
            self.admitter.admit(authority, entity)
        }
        fn revoke_entity(&mut self, authority: Self::Authority, entity: EntityId) -> bool {
            self.admitter.revoke_entity(authority, entity)
        }
        fn check_capability(
            &self,
            caller: Self::Caller,
            capability: CapabilityHandle,
            needed: aios_contracts::Rights,
        ) -> bool {
            self.admitter.check_capability(caller, capability, needed)
        }
        fn ipc_send(
            &mut self,
            _caller: Self::Caller,
            message: aios_contracts::IpcMessage,
        ) -> Result<u64, RingError> {
            if self.inner.qlen >= 8 {
                return Err(RingError::Full);
            }
            self.inner.queue[self.inner.qlen] = Some(message.to_signal());
            self.inner.qlen += 1;
            Ok(message.word)
        }
        fn ipc_recv(
            &mut self,
            _caller: aios_kernel::CallerContext,
            _capability: CapabilityHandle,
        ) -> Result<Signal, RingError> {
            Err(RingError::Empty)
        }
        fn alloc_stream(&mut self, _caller: aios_kernel::CallerContext) -> Option<SignalHandle> {
            Some(SignalHandle::new(
                CapabilityHandle::new(
                    9,
                    1,
                    aios_contracts::Rights::READ
                        .union(aios_contracts::Rights::WRITE)
                        .union(aios_contracts::Rights::MAP),
                ),
                0,
                1,
            ))
        }
        fn grant_stream_read(
            &mut self,
            _caller: aios_kernel::CallerContext,
            handle: SignalHandle,
            _receiver: EntityId,
        ) -> Option<SignalHandle> {
            Some(handle)
        }
        fn stream_write(
            &mut self,
            _caller: aios_kernel::CallerContext,
            _handle: SignalHandle,
            data: &[u8],
        ) -> Result<(), StreamError> {
            self.inner.stream[..data.len()].copy_from_slice(data);
            self.inner.stream_len = data.len();
            Ok(())
        }
        fn stream_read(
            &self,
            _caller: aios_kernel::CallerContext,
            _handle: SignalHandle,
        ) -> Result<&[u8], StreamError> {
            Ok(&self.inner.stream[..self.inner.stream_len])
        }
        fn release_stream(
            &mut self,
            caller: aios_kernel::CallerContext,
            handle: SignalHandle,
        ) -> Result<(), StreamError> {
            self.admitter.release_stream(caller, handle)
        }
        fn capability_slots_in_use(&self) -> usize {
            self.admitter.capability_slots_in_use()
        }
        fn stream_slots_in_use(&self) -> usize {
            self.admitter.stream_slots_in_use()
        }
        fn holder_slots_in_use(&self) -> usize {
            self.admitter.holder_slots_in_use()
        }
        fn is_admitted(&self, entity: EntityId) -> bool {
            self.admitter.is_admitted(entity)
        }
        fn pending_len(&self, entity: EntityId) -> usize {
            self.admitter.pending_len(entity)
        }
    }

    #[test]
    fn fake_kernel_cannot_complete_without_recv() {
        let mut platform = FakePlatform {
            log: std::string::String::new(),
        };
        let mut kernel = FakeKernel {
            inner: FakeInner {
                queue: [None; 8],
                qlen: 0,
                stream: [0; 32],
                stream_len: 0,
            },
            admitter: aios_kernel::Kernel::new(),
        };
        let mut store = crate::storage::MemoryStore::new();
        assert!(!run_seed_loop(&mut platform, &mut kernel, &mut store));
        assert!(platform.log.contains("ipc ping recv failed"));
    }

    #[test]
    fn seed_loop_completes_on_real_kernel() {
        let mut platform = FakePlatform {
            log: std::string::String::new(),
        };
        let mut raw = aios_kernel::Kernel::new();
        let mut kernel = crate::kernel_api::KernelAdapter::new(&mut raw);
        let mut store = crate::storage::MemoryStore::new();
        assert!(
            run_seed_loop(&mut platform, &mut kernel, &mut store),
            "log:\n{}",
            platform.log
        );
        assert!(platform.log.contains("IPC round-trip ok"));
        assert!(platform.log.contains("stream buffer zero-copy ok"));
        assert!(platform.log.contains("user record persisted"));
        assert!(platform.log.contains("pramana: admission bounded"));
        assert!(platform.log.contains("viveka: cadence balance ok"));
        assert!(platform.log.contains("pratyaksha: isolated perception ok"));
        assert!(platform.log.contains("niscaya: rung 5 santa"));
        assert!(platform.log.contains("stillness: enter"));
        assert!(!platform.log.contains("AIOS_CYCLE2_COMPLETE"));
        assert_eq!(store.get(), b"user-durable:cycle1");
        let _ = kernel;
    }
}
