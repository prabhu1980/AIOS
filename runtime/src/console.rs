//! Calm Annamaya Cycle 2 text console helpers.

use crate::platform::Platform;

/// Prints the boot banner.
pub fn banner(platform: &mut impl Platform) {
    platform.writeln("AIOS 0.2 Vijnanamaya intuition sheath");
    platform.writeln("AIOS 0.1 Anandamaya core");
    platform.write("arch: ");
    platform.writeln(platform.arch_name());
}

/// Prints the Cycle 1 calm status.
pub fn calm_status(platform: &mut impl Platform) {
    platform.writeln("AIOS status: sample entity healthy after bounded restart");
}
