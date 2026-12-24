//! Serial console. Architecture HAL owns the device registers.

#![forbid(unsafe_code)]

/// Writes a string to the serial console.
pub fn write(text: &str) {
    crate::arch::serial_write(text);
}

/// Returns true when the UART accepted every byte. A timeout can leave a
/// partial prefix on the wire. Acceptance does not imply a remote receipt.
#[must_use]
pub fn try_write(text: &str) -> bool {
    crate::arch::serial_try_write(text)
}

/// Writes a string and a newline.
pub fn writeln(text: &str) {
    write(text);
    write("\n");
}

/// Reads at most one byte without waiting. The foreground loop owns RX.
pub fn try_read_byte() -> Option<u8> {
    crate::arch::serial_try_read()
}

#[cfg(test)]
mod tests {
    #[test]
    fn host_console_is_quiet() {
        assert_eq!(super::try_read_byte(), None);
    }

    #[test]
    fn host_console_accepts_formatted_output() {
        assert!(super::try_write(""));
        assert!(super::try_write("STATUS tick=11\n"));
    }
}
