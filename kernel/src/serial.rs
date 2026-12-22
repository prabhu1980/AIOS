//! Serial console. Architecture HAL owns the device registers.

#![forbid(unsafe_code)]

/// Writes a string to the serial console.
pub fn write(text: &str) {
    crate::arch::serial_write(text);
}

/// Writes a string and a newline.
pub fn writeln(text: &str) {
    write(text);
    write("\n");
}
