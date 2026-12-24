//! UEFI A/B boot stub. Slot A runs Cycles 1–3, exits UEFI Boot Services,
//! arms OS-owned exceptions, 100 Hz timer IRQ, deadman watchdog, live
//! `HardwareKalaClock`, and enters Ānandamaya's infinite `stillness::run_cycle`.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
mod uefi_boot {
    use core::panic::PanicInfo;

    use aios_kernel::arch;
    use aios_kernel::serial;
    use aios_kernel::stillness::{cycle_step, run_cycle};
    use aios_kernel::time;
    use aios_kernel::watchdog;
    use aios_kernel::Kernel;
    use aios_runtime::platform::{HardwareKalaClock, Platform};
    use aios_runtime::run_seed_loop;

    /// *Ekādaśa* (`11`) real hardware timer IRQs observed to prove live `Kāla` & wake.
    const GROUNDING_IRQ_BEATS: u64 = 11;
    /// Generous bound on `cycle_step` iterations while awaiting `GROUNDING_IRQ_BEATS`.
    const MEM_MAP_BUF_LEN: usize = 32 * 1024;
    const EXIT_BS_RETRIES: usize = 4;

    struct KernelPlatform;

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
    ) -> Result<(), ()> {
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
            for _ in 0..EXIT_BS_RETRIES {
                let mut map_size = map_buf.len();
                let mut map_key = 0usize;
                let mut desc_size = 0usize;
                let mut desc_ver = 0u32;
                let status = ((*boot).get_memory_map)(
                    &mut map_size,
                    map_buf.as_mut_ptr(),
                    &mut map_key,
                    &mut desc_size,
                    &mut desc_ver,
                );
                if status != 0 {
                    return Err(());
                }
                let exit_status = ((*boot).exit_boot_services)(image, map_key);
                if exit_status == 0 {
                    return Ok(());
                }
            }
        }
        Err(())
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
    static STORE: BootCell<aios_runtime::storage::MemoryStore> =
        BootCell::new(aios_runtime::storage::MemoryStore::new());
    static MEM_MAP: BootCell<[u8; MEM_MAP_BUF_LEN]> = BootCell::new([0u8; MEM_MAP_BUF_LEN]);
    static BOOT_ENTERED: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);

    fn boot_statics() -> (
        &'static mut Kernel,
        &'static mut aios_runtime::storage::MemoryStore,
        &'static mut [u8; MEM_MAP_BUF_LEN],
    ) {
        // SAFETY: `efi_main` is the unique UEFI entry and sets `BOOT_ENTERED`
        // before this call. Boot is single-threaded. These statics live for the
        // image lifetime and are not aliased after the references are created.
        unsafe {
            (
                &mut *KERNEL.as_mut_ptr(),
                &mut *STORE.as_mut_ptr(),
                &mut *MEM_MAP.as_mut_ptr(),
            )
        }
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
        let mut platform = KernelPlatform;
        let (kernel, store, map_buf) = boot_statics();
        let mut adapter = aios_runtime::kernel_api::KernelAdapter::new(kernel);
        let seed_ok = run_seed_loop(&mut platform, &mut adapter, store);
        if disable_watchdog(sys).is_err() {
            fail_boot();
        }
        if !seed_ok {
            fail_boot();
        }

        // Cycle 3.5 bare-metal grounding: exit UEFI Boot Services, claim exceptions
        // and the 100 Hz hardware timer IRQ, arm the deadman watchdog, prove 11 real
        // IRQ beats advance `HardwareKalaClock`, then enter infinite `stillness::run_cycle`.
        if exit_boot_services(image, sys, map_buf).is_err() {
            serial::writeln("baremetal failed: exit_boot_services");
            fail_boot();
        }
        serial::writeln("baremetal: exit_boot_services ok");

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
        serial::writeln("AIOS_CYCLE2_COMPLETE");
        serial::writeln("AIOS_CYCLE3_COMPLETE");
        serial::writeln("AIOS_CYCLE35_GROUNDED");

        // Infinite Ānandamaya cycle: sleeps in hardware stillness (`HLT`/`WFI`),
        // wakes on every real timer IRQ, refreshes the deadman watchdog, and
        // returns immediately to stillness forever.
        let cycle_seen = core::cell::Cell::new(kala.sample());
        run_cycle(
            || time::irq_ticks() != cycle_seen.get(),
            || {
                cycle_seen.set(kala.sample());
                watchdog::pet();
            },
        );
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {}
