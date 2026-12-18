/// Memory bus as seen by the 68000.
///
/// Addresses are 24 bits (the CPU masks them before calling the bus) and the
/// data bus is 16 bits wide, big-endian. A normal bus cycle lasts 4 clocks:
/// the CPU calls [`Bus::tick`] before each access and for internal cycles,
/// so a machine can advance its other components (VDP, Z80, timers) there.
pub trait Bus {
    fn read_byte(&mut self, addr: u32) -> u8;

    /// `addr` is always even.
    fn read_word(&mut self, addr: u32) -> u16;

    fn write_byte(&mut self, addr: u32, value: u8);

    /// `addr` is always even.
    fn write_word(&mut self, addr: u32, value: u16);

    /// Advances time by `cycles` CPU clocks. Default: does nothing.
    fn tick(&mut self, _cycles: u32) {}

    /// Interrupt acknowledge for `level` (1 to 7): returns the vector
    /// number. Default: autovector (24 + level), as used by the Mega Drive
    /// and the TI-89.
    fn interrupt_ack(&mut self, level: u8) -> u8 {
        24 + level
    }
}
