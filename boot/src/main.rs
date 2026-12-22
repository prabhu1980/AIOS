//! UEFI A/B boot stub. Slot A is the Cycle 1 image.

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

    #[no_mangle]
    pub extern "efiapi" fn efi_main(
        _image: *mut core::ffi::c_void,
        _table: *mut core::ffi::c_void,
    ) -> usize {
        arch::init();
        serial::writeln("boot slot A");
        let mut platform = KernelPlatform;
        let mut kernel = Kernel::new();
        let _ = run_seed_loop(&mut platform, &mut kernel);
        enter_stillness();
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {}
