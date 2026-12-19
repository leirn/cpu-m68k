/// Bus as seen by the 68000: the common [`cpu_bus::Bus16`] memory bus, plus
/// the interrupt acknowledge cycle.
///
/// Addresses are 24 bits (the CPU masks them before calling the bus) and the
/// data bus is 16 bits wide, big-endian. A normal bus cycle lasts 4 clocks:
/// the CPU calls `tick` before each access and for internal cycles, so a
/// machine can advance its other components (VDP, Z80, timers) there.
pub trait Bus: cpu_bus::Bus16 {
    /// Interrupt acknowledge for `level` (1 to 7): returns the vector
    /// number. Default: autovector (24 + level), as used by the Mega Drive
    /// and the TI-89.
    fn interrupt_ack(&mut self, level: u8) -> u8 {
        24 + level
    }

    /// The RESET instruction pulses the reset line of the other devices
    /// for 124 clocks; the CPU itself is not reset. Default: nothing.
    fn reset_devices(&mut self) {}
}
