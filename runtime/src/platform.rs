//! Platform services used by the seed loop.

/// Console, clock, and durable storage for Cycle 1.
pub trait Platform {
    /// Writes text to the Cycle 1 console.
    fn write(&mut self, text: &str);
    /// Writes a line.
    fn writeln(&mut self, text: &str) {
        self.write(text);
        self.write("\n");
    }
    /// Monotonic ticks.
    fn ticks(&self) -> u64;
    /// Architecture name.
    fn arch_name(&self) -> &'static str;
}
