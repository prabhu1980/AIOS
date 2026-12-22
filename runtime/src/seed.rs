//! Cycle 1 seed loop: boot proof, IPC, introspection, persist, fault, recover.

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
pub trait SeedKernel {
    /// Admits an entity and returns a sealed caller plus endpoint.
    fn admit(
        &mut self,
        entity: EntityId,
    ) -> Option<(aios_kernel::CallerContext, aios_contracts::CapabilityHandle)>;
    /// Sends IPC.
    fn ipc_send(
        &mut self,
        caller: aios_kernel::CallerContext,
        message: IpcMessage,
    ) -> Result<u64, aios_contracts::RingError>;
    /// Receives IPC.
    fn ipc_recv(
        &mut self,
        caller: aios_kernel::CallerContext,
        capability: aios_contracts::CapabilityHandle,
    ) -> Result<aios_contracts::Signal, aios_contracts::RingError>;
    /// Allocates a stream.
    fn alloc_stream(&mut self, caller: aios_kernel::CallerContext) -> Option<SignalHandle>;
    /// Grants a receiver read authority on a shared buffer.
    fn grant_stream_read(
        &mut self,
        caller: aios_kernel::CallerContext,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle>;
    /// Writes a stream.
    fn stream_write(
        &mut self,
        caller: aios_kernel::CallerContext,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), aios_contracts::StreamError>;
    /// Reads a stream.
    fn stream_read(
        &self,
        caller: aios_kernel::CallerContext,
        handle: SignalHandle,
    ) -> Result<&[u8], aios_contracts::StreamError>;
    /// Persists the user record.
    fn persist_user_record(&mut self, data: &[u8]) -> bool;
    /// Reads the user record.
    fn user_record(&self) -> &[u8];
}

/// Runs the Cycle 1 seed loop. Returns true when every step succeeds.
pub fn run_seed_loop<P: Platform, K: SeedKernel>(platform: &mut P, kernel: &mut K) -> bool {
    console::banner(platform);
    platform.writeln("stillness: armed");
    platform.writeln("cadence rings: reflex vital intelligence background");

    let (core, core_cap) = match kernel.admit(EntityId::CORE) {
        Some(admitted) => admitted,
        None => return fail(platform, "capability grant failed"),
    };
    let (sample, sample_cap) = match kernel.admit(EntityId::SAMPLE) {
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
    let ping = match kernel.ipc_recv(sample, sample_cap) {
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
            sample,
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

    let stream = match kernel.alloc_stream(sample) {
        Some(handle) => handle,
        None => return fail(platform, "stream alloc failed"),
    };
    if kernel
        .stream_write(sample, stream, b"zero-copy-seed")
        .is_err()
    {
        return fail(platform, "stream write failed");
    }
    let core_read = match kernel.grant_stream_read(sample, stream, EntityId::CORE) {
        Some(handle) => handle,
        None => return fail(platform, "stream grant failed"),
    };
    if kernel
        .ipc_send(
            sample,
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

    let mut store = MemoryStore::new();
    if !store.put(b"user-durable:cycle1") || !kernel.persist_user_record(store.get()) {
        return fail(platform, "persist failed");
    }
    if kernel.user_record() != b"user-durable:cycle1" {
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
    platform.writeln("stillness: enter");
    platform.writeln("AIOS_CYCLE1_COMPLETE");
    let _ = platform.ticks();
    true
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
    use super::{run_seed_loop, SeedKernel};
    use crate::platform::Platform;
    use aios_contracts::{
        CapabilityHandle, EntityId, RingError, Signal, SignalHandle, StreamError,
    };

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
        record: [u8; 32],
        record_len: usize,
    }

    impl SeedKernel for FakeKernel {
        fn admit(
            &mut self,
            entity: EntityId,
        ) -> Option<(aios_kernel::CallerContext, CapabilityHandle)> {
            self.admitter.admit(entity)
        }
        fn ipc_send(
            &mut self,
            _caller: aios_kernel::CallerContext,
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
        fn persist_user_record(&mut self, data: &[u8]) -> bool {
            self.inner.record[..data.len()].copy_from_slice(data);
            self.inner.record_len = data.len();
            true
        }
        fn user_record(&self) -> &[u8] {
            &self.inner.record[..self.inner.record_len]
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
                record: [0; 32],
                record_len: 0,
            },
            admitter: aios_kernel::Kernel::new(),
        };
        assert!(!run_seed_loop(&mut platform, &mut kernel));
        assert!(platform.log.contains("ipc ping recv failed"));
    }

    #[test]
    fn seed_loop_completes_on_real_kernel() {
        let mut platform = FakePlatform {
            log: std::string::String::new(),
        };
        let mut kernel = aios_kernel::Kernel::new();
        assert!(run_seed_loop(&mut platform, &mut kernel));
        assert!(platform.log.contains("IPC round-trip ok"));
        assert!(platform.log.contains("stream buffer zero-copy ok"));
        assert!(platform.log.contains("AIOS_CYCLE1_COMPLETE"));
        assert_eq!(kernel.user_record(), b"user-durable:cycle1");
    }
}
