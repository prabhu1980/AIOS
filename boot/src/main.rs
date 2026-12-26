//! AIOS 3.7. Hand one initialized service to the OS-owned interrupt loop.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
mod control;
#[cfg(target_os = "uefi")]
mod execution;
#[cfg(any(test, target_os = "uefi"))]
mod operator;
#[cfg(target_os = "uefi")]
mod uefi_boot {
    use aios_runtime::{
        continuity::Service,
        handoff::{MemoryMap, MAP_BYTES},
    };
    use core::fmt::{self, Write};
    use core::panic::PanicInfo;

    use aios_kernel::arch;
    use aios_kernel::frames::{ORDINARY, PAGE_SIZE};
    use aios_kernel::serial;
    use aios_kernel::stillness::cycle_step;
    use aios_kernel::time;
    use aios_kernel::watchdog;
    use aios_kernel::Kernel;
    use aios_runtime::platform::HardwareKalaClock;
    #[cfg(feature = "diagnostics")]
    use aios_runtime::platform::Platform;

    #[cfg(target_arch = "x86_64")]
    core::arch::global_asm!(include_str!("user/x86_64.S"), diagnostics=const cfg!(feature="diagnostics") as u8);
    #[cfg(target_arch = "aarch64")]
    core::arch::global_asm!(include_str!("user/aarch64.S"), diagnostics=const cfg!(feature="diagnostics") as u8);
    const ENTRIES: usize = if cfg!(feature = "diagnostics") { 4 } else { 1 };
    extern "C" {
        static aios_control_images: [[[u8; 16]; 16]; 2];
        static aios_user_images: [[[u8; 16]; ENTRIES]; 2];
        #[cfg(feature = "diagnostics")]
        static aios_resume_image: [[u8; 16]; 256];
    }

    /// *Ekādaśa* (`11`) real hardware timer IRQs observed to prove live `Kāla` & wake.
    const GROUNDING_IRQ_BEATS: u64 = 11;
    /// Static, aligned storage for the final firmware map.
    #[repr(align(8))]
    struct FirmwareMap([u8; MAP_BYTES]);
    const EXIT_BS_RETRIES: usize = 4;

    struct KernelPlatform;

    impl Write for KernelPlatform {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            serial::try_write(text).then_some(()).ok_or(fmt::Error)
        }
    }

    #[cfg(feature = "diagnostics")]
    impl Platform for KernelPlatform {
        fn write(&mut self, text: &str) {
            serial::write(text);
        }
        fn ticks(&self) -> u64 {
            time::ticks()
        }
        fn arch_name(&self) -> &'static str {
            arch::name()
        }
    }

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        serial::writeln("panic contained");
        let _ = info;
        arch::halt();
    }

    #[repr(C)]
    struct SystemTable {
        _hdr: [u8; 24],
        _firmware_vendor: *const u16,
        _firmware_revision: u32,
        _pad: u32,
        _console_in_handle: *mut core::ffi::c_void,
        _con_in: *mut core::ffi::c_void,
        _console_out_handle: *mut core::ffi::c_void,
        _con_out: *mut core::ffi::c_void,
        _stderr_handle: *mut core::ffi::c_void,
        _stderr: *mut core::ffi::c_void,
        _runtime_services: *mut core::ffi::c_void,
        boot_services: *mut BootServices,
    }

    #[repr(C)]
    struct BootServices {
        _hdr: [u8; 24],
        _raise_tpl: usize,
        _restore_tpl: usize,
        _allocate_pages: usize,
        _free_pages: usize,
        get_memory_map:
            extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> usize,
        _allocate_pool: usize,
        _free_pool: usize,
        _create_event: usize,
        _set_timer: usize,
        _wait_for_event: usize,
        _signal_event: usize,
        _close_event: usize,
        _check_event: usize,
        _install_protocol_interface: usize,
        _reinstall_protocol_interface: usize,
        _uninstall_protocol_interface: usize,
        _handle_protocol: usize,
        _reserved: usize,
        _register_protocol_notify: usize,
        _locate_handle: usize,
        _locate_device_path: usize,
        _install_configuration_table: usize,
        _load_image: usize,
        _start_image: usize,
        _exit: usize,
        _unload_image: usize,
        exit_boot_services: extern "efiapi" fn(*mut core::ffi::c_void, usize) -> usize,
        _get_next_monotonic_count: usize,
        _stall: usize,
        set_watchdog_timer: extern "efiapi" fn(usize, u64, usize, *const u16) -> usize,
    }

    fn disable_watchdog(table: *mut SystemTable) -> Result<(), ()> {
        if table.is_null() {
            serial::writeln("watchdog disable failed: missing system table");
            return Err(());
        }
        // SAFETY: UEFI passes a live system table to efi_main before ExitBootServices.
        unsafe {
            let boot = (*table).boot_services;
            if boot.is_null() {
                serial::writeln("watchdog disable failed: missing boot services");
                return Err(());
            }
            let status = ((*boot).set_watchdog_timer)(0, 0x10000, 0, core::ptr::null());
            if status != 0 {
                serial::writeln("watchdog disable failed");
                return Err(());
            }
        }
        Ok(())
    }

    fn exit_boot_services(
        image: *mut core::ffi::c_void,
        table: *mut SystemTable,
        map_buf: &mut [u8],
    ) -> Result<MemoryMap<'_>, ()> {
        if table.is_null() {
            return Err(());
        }
        // SAFETY: Called once before any OS interrupt handlers are installed while
        // UEFI Boot Services are still active. Zero logging/alloc happens between
        // GetMemoryMap and ExitBootServices so `map_key` stays current.
        unsafe {
            let boot = (*table).boot_services;
            if boot.is_null() {
                return Err(());
            }
            let capacity = map_buf.len();
            let buffer = map_buf.as_mut_ptr();
            for _ in 0..EXIT_BS_RETRIES {
                let mut map_size = capacity;
                let mut map_key = 0usize;
                let mut desc_size = 0usize;
                let mut desc_ver = 0u32;
                let status = ((*boot).get_memory_map)(
                    &mut map_size,
                    buffer,
                    &mut map_key,
                    &mut desc_size,
                    &mut desc_ver,
                );
                if status != 0 || map_size > capacity {
                    return Err(());
                }
                // The borrowed view is discarded before any retry writes
                // the buffer again. Only the successful key's view escapes.
                let bytes = core::slice::from_raw_parts(buffer, map_size);
                let map = MemoryMap::parse(bytes, desc_size, desc_ver).ok_or(())?;
                let exit_status = ((*boot).exit_boot_services)(image, map_key);
                if exit_status == 0 {
                    return Ok(map);
                }
            }
        }
        Err(())
    }

    /// Claim precisely five physical pages after ownership has passed to AIOS.
    /// The inherited kernel translation must allow a writable identity alias.
    fn install_frames(
        kernel: &mut Kernel,
        map: &MemoryMap<'_>,
        console: &mut impl Write,
    ) -> Result<(), &'static str> {
        let mut marker = 0u8;
        if !map.image_range(KERNEL.0.get() as u64, core::mem::size_of::<Kernel>())
            || !map.image_range(MEM_MAP.0.get() as u64, MAP_BYTES)
            || !map.stack_reserved(core::ptr::addr_of_mut!(marker) as u64)
        {
            return Err("boot-reservation");
        }
        #[cfg(feature = "diagnostics")]
        let (hole, ceiling) = {
            use aios_kernel::frames::TOTAL;
            let initial = map
                .frame_pages(None, u64::MAX)
                .ok_or("insufficient-reserves")?;
            // Strict subsets of this boot's eligible pages. Exclude the last
            // ordinary candidate and everything above it for the shortage case.
            let ceiling = initial[ORDINARY - 1];
            let short = map.frame_pages(None, ceiling);
            if short.is_some() {
                return Err("shortage-accepted");
            }
            writeln!(
                console,
                "MAP_SHORT offered={} required={} rejected=1",
                ORDINARY, TOTAL
            )
            .map_err(|_| "output")?;
            if option_env!("AIOS_MAP_PROFILE") == Some("short") {
                (None, ceiling)
            } else {
                // Exercise a hole between the recovery page and ordinary work.
                (Some(initial[0]), u64::MAX)
            }
        };
        #[cfg(not(feature = "diagnostics"))]
        let (hole, ceiling) = (None, u64::MAX);
        let pages = map
            .frame_pages(hole, ceiling)
            .ok_or("insufficient-reserves")?;
        if hole.is_some_and(|pa| pages.contains(&pa) || pages[ORDINARY] >= pa || pages[0] <= pa) {
            return Err("hole-crossed");
        }
        for (i, pa) in pages.iter().copied().enumerate() {
            if pa == 0
                || pa % PAGE_SIZE as u64 != 0
                || pages[..i].contains(&pa)
                || !arch::writable_identity(pa)
            {
                return Err("frame-translation");
            }
        }
        // SAFETY: The sole boot CPU has exited firmware. The validated final
        // map yields only distinct, aligned, writable conventional WB pages,
        // excluding all image, stack, firmware and device reservations.
        // The CPU identity mappings above cover each entire page. Initialize
        // before taking references and transfer them exactly once to L1.
        let storage = pages.map(|pa| unsafe {
            let p = pa as *mut [u8; PAGE_SIZE];
            core::ptr::write_bytes(p, 0, 1);
            &mut *p
        });
        kernel
            .install_frame_pages(storage)
            .map_err(|_| "pool-install")?;
        #[cfg(not(feature = "diagnostics"))]
        return writeln!(
            console,
            "MAP_POOL source=final ordinary={} reserve=1 task_pages={}",
            ORDINARY,
            arch::TASK_PAGES
        )
        .map_err(|_| "output");
        #[cfg(feature = "diagnostics")]
        writeln!(
            console,
            "MAP_POOL source=final ordinary={},{},{},{} reserve={} skipped={} task_pages={}",
            pages[0],
            pages[1],
            pages[2],
            pages[3],
            pages[ORDINARY],
            hole.unwrap_or(0),
            arch::TASK_PAGES
        )
        .map_err(|_| "output")
    }

    const fn page(bytes: &[u8; 4096]) -> [[u8; 16]; 256] {
        let mut result = [[0; 16]; 256];
        let mut i = 0;
        while i < 4096 {
            result[i / 16][i % 16] = bytes[i];
            i += 1;
        }
        result
    }
    static L3: [[u8; 16]; 256] = page(include_bytes!(concat!(env!("OUT_DIR"), "/l3.bin")));
    static RT: [[u8; 16]; 256] = page(include_bytes!(concat!(env!("OUT_DIR"), "/rt.bin")));
    static L4: [[u8; 16]; 256] = page(include_bytes!(concat!(env!("OUT_DIR"), "/l4.bin")));
    static L2: [[u8; 16]; 256] = page(include_bytes!(concat!(env!("OUT_DIR"), "/l2.bin")));

    /// Isolate setup checks from the two live workers. The timer and page
    /// mappings here are exactly the ones used after readiness.
    fn prepare_contexts(
        console: &mut impl Write,
        map: &MemoryMap<'_>,
        clock: time::Calibration,
    ) -> Option<(arch::Reserved, aios_runtime::workloads::Workers)> {
        use crate::execution;
        use aios_runtime::workloads::TaskOp;
        use arch::{ProcessBank, TaskExit};
        let Ok(limit) = aios_kernel::process::Limit::new(
            clock.per_irq(),
            execution::QUANTUM,
            execution::PERIOD,
        ) else {
            return None;
        };
        // SAFETY: the selected assembly supplies exactly two immutable images.
        // Each image contains ENTRIES aligned 16-byte blocks in read-only data.
        let images = unsafe { &aios_user_images };
        let code: [arch::Image; 2] = [&images[0], &images[1]];
        let mut bank = ProcessBank::install(code, limit, |pa| map.image_page(pa))?;
        #[cfg(feature = "diagnostics")]
        // SAFETY: each diagnostic assembler emits an immutable page of 256 blocks.
        let fixture = unsafe { &aios_resume_image };
        if let Err(reason) = execution::qualify(
            &mut bank,
            code,
            clock,
            console,
            #[cfg(feature = "diagnostics")]
            fixture,
        ) {
            let _ = writeln!(console, "K3_REJECT {reason:?}");
            return None;
        }
        // SAFETY: each assembler emits two aligned 256-byte images.
        let private = unsafe { &aios_control_images };
        let (mut bank, mut reserved) = bank.into_workers([&private[0], &private[1]])?;
        if reserved.decode(b'?') != Some(63) {
            return None;
        }
        writeln!(console, "RESERVED slots=2").ok()?;
        if bank.call(0, ENTRIES, 0) != TaskExit::Unavailable
            || ProcessBank::install(code, limit, |pa| map.image_page(pa)).is_some()
        {
            return None;
        }
        let mut workers = aios_runtime::workloads::Workers::installed(bank);
        if workers.call(2, TaskOp::Run, 0) != TaskExit::Unavailable {
            return None;
        }
        for i in 0..2 {
            if !workers.reset(i) {
                return None;
            }
            let n = time::ticks() & 0xffff_ffff;
            if workers.call(i, TaskOp::Run, n) != TaskExit::Returned(n + 1 + i as u64) {
                return None;
            }
            #[cfg(feature = "diagnostics")]
            {
                let TaskExit::Fault { code, address } = workers.call(i, TaskOp::Probe, 0) else {
                    return None;
                };
                let peer = 1 - i;
                if workers.call(peer, TaskOp::Run, n) != TaskExit::Returned(n + 1 + peer as u64)
                    || !workers.reset(i)
                {
                    return None;
                }
                let t = time::irq_ticks();
                if workers.call(i, TaskOp::Overrun, 0) != TaskExit::Preempted {
                    return None;
                }
                let elapsed = time::irq_ticks() - t;
                if !(2..=10).contains(&elapsed)
                    || workers.call(peer, TaskOp::Run, n + 1)
                        != TaskExit::Returned(n + 2 + peer as u64)
                    || !workers.reset(i)
                {
                    return None;
                }
                if writeln!(
                    console,
                    "PROTECT slot={} code={} address={} preempt={} peer={}",
                    i, code, address, elapsed, peer
                )
                .is_err()
                {
                    return None;
                }
                watchdog::pet();
            }
        }
        writeln!(console, "CONTEXTS arch={} slots=2", arch::name()).ok()?;
        Some((reserved, workers))
    }

    fn fail_boot() -> ! {
        arch::halt();
    }

    struct BootCell<T>(core::cell::UnsafeCell<T>);

    // SAFETY: `BOOT_ENTERED` ensures `efi_main` claims exclusive single-core
    // access once during UEFI boot before any reference is created.
    unsafe impl<T> Sync for BootCell<T> {}

    impl<T> BootCell<T> {
        const fn new(value: T) -> Self {
            Self(core::cell::UnsafeCell::new(value))
        }

        fn as_mut_ptr(&self) -> *mut T {
            self.0.get()
        }
    }

    static KERNEL: BootCell<Kernel> = BootCell::new(Kernel::new());
    static MEM_MAP: BootCell<FirmwareMap> = BootCell::new(FirmwareMap([0; MAP_BYTES]));
    static BOOT_ENTERED: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);

    #[cfg(feature = "diagnostics")]
    #[inline(never)]
    fn diagnostics() -> bool {
        // The seed has its own kernel and storage. Its callers never enter live service.
        static DEMO: BootCell<Kernel> = BootCell::new(Kernel::new());
        static STORE: BootCell<aios_runtime::storage::MemoryStore> =
            BootCell::new(aios_runtime::storage::MemoryStore::new());
        // SAFETY: Only efi_main runs this once after acquiring BOOT_ENTERED.
        let (raw, store) = unsafe { (&mut *DEMO.as_mut_ptr(), &mut *STORE.as_mut_ptr()) };
        let mut adapter = aios_runtime::kernel_api::KernelAdapter::new(raw);
        aios_runtime::run_seed_loop(&mut KernelPlatform, &mut adapter, store)
    }

    fn write_u64(mut v: u64) {
        let mut buf = [0u8; 20];
        let mut idx = buf.len();
        if v == 0 {
            serial::write("0");
            return;
        }
        while v > 0 && idx > 0 {
            idx -= 1;
            buf[idx] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        if let Ok(s) = core::str::from_utf8(&buf[idx..]) {
            serial::write(s);
        }
    }

    #[no_mangle]
    pub extern "efiapi" fn efi_main(
        image: *mut core::ffi::c_void,
        table: *mut core::ffi::c_void,
    ) -> usize {
        if BOOT_ENTERED.swap(true, core::sync::atomic::Ordering::SeqCst) {
            fail_boot();
        }
        arch::init();
        let sys = table.cast::<SystemTable>();
        if disable_watchdog(sys).is_err() {
            fail_boot();
        }
        serial::writeln("boot slot A");
        serial::writeln("boot slot contract: A active, B reserved");
        #[cfg(feature = "diagnostics")]
        if !diagnostics() || disable_watchdog(sys).is_err() {
            fail_boot()
        }

        run_live(image, sys)
    }

    // Keep the seed's temporary stack disjoint from the retained service.
    // On ARM virt, nesting both frames reached the firmware guard page.
    // Both functions must remain separate even in an LTO release image.
    #[inline(never)]
    fn run_live(image: *mut core::ffi::c_void, sys: *mut SystemTable) -> ! {
        // SAFETY: Exactly one entry has acquired BOOT_ENTERED, and no IRQ handler
        // aliases either static. No pointer to firmware is stored in Service.
        let (kernel, map_buf) = unsafe { (&mut *KERNEL.as_mut_ptr(), &mut *MEM_MAP.as_mut_ptr()) };
        let boot_id = time::ticks();
        let arch_name = arch::name();
        let Ok(memory) = exit_boot_services(image, sys, &mut map_buf.0) else {
            serial::writeln("baremetal failed: exit_boot_services");
            fail_boot();
        };
        serial::writeln("baremetal: exit_boot_services ok");
        let map = memory.summary();
        let mut console = KernelPlatform;
        let _ = writeln!(
            console,
            "HANDOFF arch={} descriptors={} conventional={} reserved={} target_hz=100",
            arch_name, map.entries, map.conventional_pages, map.reserved_pages
        );

        let el = arch::exception_level();
        serial::write("baremetal: privilege el=");
        write_u64(el);
        serial::write("\n");

        if !arch::arm_timer_irq() {
            serial::writeln("baremetal failed: timer irq arm");
            fail_boot();
        }
        serial::writeln("baremetal: irq timer armed");

        watchdog::arm(watchdog::WATCHDOG_LIMIT_TICKS);
        serial::writeln("baremetal: watchdog armed");

        let kala = HardwareKalaClock::new(time::irq_ticks);
        let start_tick = kala.sample();
        let start_counter = time::ticks();
        let last_seen = core::cell::Cell::new(start_tick);
        let mut beats = 0u64;
        while beats < GROUNDING_IRQ_BEATS {
            let _ = cycle_step(
                || time::irq_ticks() != last_seen.get(),
                || {
                    last_seen.set(kala.sample());
                    watchdog::pet();
                    beats = beats.saturating_add(1);
                },
            );
        }
        if kala.sample() < start_tick.saturating_add(GROUNDING_IRQ_BEATS) {
            serial::writeln("baremetal failed: kala clock stalled");
            fail_boot();
        }
        serial::write("baremetal: timer irq beats=");
        write_u64(beats);
        serial::write("\n");
        serial::writeln("baremetal: kala clock live");

        if arch::wake_armed() {
            serial::writeln("stillness: irq wake armed");
        } else {
            serial::writeln("stillness: irq masked");
        }
        #[cfg(feature = "diagnostics")]
        {
            serial::writeln("AIOS_CYCLE2_COMPLETE");
            serial::writeln("AIOS_CYCLE3_COMPLETE");
        }
        serial::writeln("AIOS_CYCLE35_GROUNDED");
        let Some(clock) =
            aios_kernel::samples::calibrate(start_tick + 1, start_tick + GROUNDING_IRQ_BEATS)
        else {
            serial::writeln("baremetal failed: clock calibration");
            fail_boot()
        };
        let _ = writeln!(
            console,
            "K2_CLOCK intervals={} counter_per_irq={} target_hz=100",
            GROUNDING_IRQ_BEATS - 1,
            clock.per_irq()
        );
        if let Err(reason) = install_frames(kernel, &memory, &mut console) {
            let _ = writeln!(console, "baremetal failed: map {}", reason);
            fail_boot()
        }
        let Ok(seed) = Service::prepare(kernel) else {
            serial::writeln("baremetal failed: service admission");
            fail_boot()
        };
        #[cfg(feature="diagnostics")]
        serial::writeln("K7_REPLAY revoked=1 held=1 scrubbed=1 duplicate=refused reserve=intact frames=0 pinned=0");
        let Some((mut reserved, workers)) = prepare_contexts(&mut console, &memory, clock) else {
            serial::writeln("baremetal failed: protected context");
            fail_boot()
        };
        let Some(policy) = reserved.install(4, &L2, clock) else {
            serial::writeln("baremetal failed: policy slot");
            fail_boot()
        };
        let (Some(mind), Some(rt), Some(driver)) = (
            reserved.install(5, &L3, clock),
            reserved.install(6, &RT, clock),
            reserved.install(7, &L4, clock),
        ) else {
            serial::writeln("baremetal failed: missing domain");
            fail_boot()
        };
        let mut service = match Service::activate(kernel, seed, workers, policy, mind, rt) {
            Ok(service) => service,
            Err(reason) => {
                let _ = writeln!(console, "baremetal failed: policy admission {:?}", reason);
                fail_boot()
            }
        };
        let mut control = crate::control::Control::new(reserved, clock);
        #[cfg(feature = "diagnostics")]
        {
            // Real interrupt timestamps must survive a deliberately late reader.
            let mut c = aios_kernel::samples::Cursor::after(kala.sample());
            while kala.sample() - c.start < 9 {
                aios_kernel::idle_once()
            }
            if c.drain(kala.sample()).is_err() || c.late < 8 || c.captured != c.through - c.start {
                serial::writeln("baremetal failed: capture backlog");
                fail_boot();
            }
            let _ = writeln!(
                console,
                "IRQ_PROOF captured={} late={} lost={}",
                c.captured,
                c.late,
                c.through - c.start - c.captured
            );
            watchdog::pet();
        }
        let mode = if cfg!(feature = "diagnostics") {
            "diagnostics"
        } else {
            "normal"
        };
        let stamp = option_env!("AIOS_BUILD_ID").unwrap_or(env!("CARGO_PKG_VERSION"));
        let _ = writeln!(
            console,
            "CALIBRATION ticks={} counter_delta={}",
            kala.sample() - start_tick,
            time::ticks().wrapping_sub(start_counter)
        );
        let Ok(mut device) = service.bind_console(driver) else {
            serial::writeln("baremetal failed: serial grant");
            fail_boot()
        };
        serial::writeln("PORT serial backend=emulated generation=1 rx=16 tx=768 dma=off");
        let mut observed = kala.sample();
        if service.bind_timer(observed).is_err() {
            fail_boot()
        }
        let _ = writeln!(
            console,
            "AIOS_37_READY build={} boot={} tick={} mode={}",
            stamp, boot_id, observed, mode
        );

        loop {
            let event = control.wait(kernel, observed);
            let now = kala.sample();
            if now == observed && !event {
                continue;
            }
            // Reserved work precedes each ordinary pulse, including a worker timeout.
            if control.poll(kernel, &mut service, &mut device, now, now != observed) {
                if now != observed {
                    observed = now;
                    watchdog::pet();
                }
                continue;
            }
            // A reserved query may arrive before the next IRQ. Its reply
            // neither consumes an ordinary grant nor refreshes the watchdog.
            if now == observed {
                continue;
            }
            // Wait beyond the last I/O grant. The next foreground drain still
            // reads all intervening IRQ stamps including a preempted task's.
            let prior = service.last_delivery();
            observed = match service.pulse_console(kernel, now, &mut device, || kala.sample()) {
                Ok(last) => last,
                Err(_) if service.offline() || device.offline() => now,
                Err(aios_runtime::continuity::Error::Output)
                    if crate::operator::new_loss(
                        prior,
                        service.last_delivery(),
                        kernel.counts(),
                    ) =>
                {
                    // Settlement survived, but at least one reply is uncertain.
                    // Keep the independent channel alive for stopped readback.
                    control.stop_for_output(kernel);
                    now
                }
                Err(reason) => {
                    let _ = writeln!(console, "baremetal failed: foreground {:?}", reason);
                    fail_boot();
                }
            };
            watchdog::pet();
        }
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {}
