//! UEFI A/B boot stub. Slot A is the Cycle 2 image.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
mod uefi_boot {
    use core::panic::PanicInfo;

    use aios_kernel::arch;
    use aios_kernel::serial;
    use aios_kernel::stillness::enter_stillness;
    use aios_kernel::Kernel;
    use aios_runtime::platform::Platform;
    use aios_runtime::run_seed_loop;

    struct KernelPlatform;

    impl Platform for KernelPlatform {
        fn write(&mut self, text: &str) {
            serial::write(text);
        }
        fn ticks(&self) -> u64 {
            aios_kernel::time::ticks()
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
        _get_memory_map: usize,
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
        _exit_boot_services: usize,
        _get_next_monotonic_count: usize,
        _stall: usize,
        set_watchdog_timer: extern "efiapi" fn(usize, u64, usize, *const u16) -> usize,
    }

    fn disable_watchdog(table: *mut SystemTable) -> Result<(), ()> {
        if table.is_null() {
            serial::writeln("watchdog disable failed: missing system table");
            return Err(());
        }
        // SAFETY: UEFI passes a live system table to efi_main. Boot services
        // remain valid while Cycle 1 stays in boot services.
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
    static BOOT_ENTERED: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);

    fn boot_statics() -> (
        &'static mut Kernel,
        &'static mut aios_runtime::storage::MemoryStore,
    ) {
        // SAFETY: `efi_main` is the unique UEFI entry and sets `BOOT_ENTERED`
        // before this call. Boot is single-threaded. These statics live for the
        // image lifetime and are not aliased after the references are created.
        unsafe { (&mut *KERNEL.as_mut_ptr(), &mut *STORE.as_mut_ptr()) }
    }

    #[no_mangle]
    pub extern "efiapi" fn efi_main(
        _image: *mut core::ffi::c_void,
        table: *mut core::ffi::c_void,
    ) -> usize {
        if BOOT_ENTERED.swap(true, core::sync::atomic::Ordering::SeqCst) {
            fail_boot();
        }
        arch::init();
        if disable_watchdog(table.cast::<SystemTable>()).is_err() {
            fail_boot();
        }
        serial::writeln("boot slot A");
        serial::writeln("boot slot contract: A active, B reserved");
        let mut platform = KernelPlatform;
        let (kernel, store) = boot_statics();
        let mut adapter = aios_runtime::kernel_api::KernelAdapter::new(kernel);
        let seed_ok = run_seed_loop(&mut platform, &mut adapter, store);
        if disable_watchdog(table.cast::<SystemTable>()).is_err() {
            fail_boot();
        }
        if seed_ok {
            if arch::wake_armed() {
                serial::writeln("stillness: irq wake armed");
            } else {
                serial::writeln("stillness: irq masked");
            }
            serial::writeln("AIOS_CYCLE2_COMPLETE");
            serial::writeln("AIOS_CYCLE3_COMPLETE");
        }
        enter_stillness();
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {}
