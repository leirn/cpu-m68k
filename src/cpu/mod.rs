//! 68000 core.
//!
//! Each instruction is written as the sequence of bus cycles the real CPU
//! performs, in the same order: prefetches (`np`), data reads and writes,
//! internal cycles. The order matters beyond timing: when a word access hits
//! an odd address, the address error frame holds the PC as advanced by the
//! prefetches done so far, and the registers as updated so far.

use crate::Bus;
use crate::decode::decode;

mod bus_cycles;
mod execute;
mod operand;

/// Status register bits.
pub mod sr {
    pub const C: u16 = 1 << 0;
    pub const V: u16 = 1 << 1;
    pub const Z: u16 = 1 << 2;
    pub const N: u16 = 1 << 3;
    pub const X: u16 = 1 << 4;
    /// Condition codes: X N Z V C
    pub const CCR: u16 = X | N | Z | V | C;
    /// Interrupt priority mask (bits 8 to 10).
    pub const IPL_MASK: u16 = 0b111 << 8;
    /// Supervisor mode.
    pub const S: u16 = 1 << 13;
    /// Trace mode.
    pub const T: u16 = 1 << 15;
    /// Bits that exist on the 68000.
    pub const VALID: u16 = T | S | IPL_MASK | CCR;
}

/// Exception vector numbers.
pub(crate) mod vector {
    pub const ADDRESS_ERROR: u8 = 3;
    pub const ILLEGAL_INSTRUCTION: u8 = 4;
    pub const ZERO_DIVIDE: u8 = 5;
    pub const CHK: u8 = 6;
    pub const TRAPV: u8 = 7;
    pub const PRIVILEGE_VIOLATION: u8 = 8;
    pub const TRACE: u8 = 9;
    pub const LINE_A: u8 = 10;
    pub const LINE_F: u8 = 11;
    /// TRAP #0, TRAP #n is TRAP_BASE + n
    pub const TRAP_BASE: u8 = 32;
}

/// Programmer-visible registers. A7 is not stored directly: it is USP or
/// SSP depending on the S bit (see [`Registers::sp`]).
///
/// `pc` is the address of the next opcode once an instruction is done: the
/// word in `prefetch[0]` of [`Cpu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Registers {
    pub d: [u32; 8],
    /// A0 to A6.
    pub a: [u32; 7],
    pub usp: u32,
    pub ssp: u32,
    pub sr: u16,
    pub pc: u32,
}

impl Registers {
    pub fn supervisor(&self) -> bool {
        self.sr & sr::S != 0
    }

    /// Active stack pointer (A7).
    pub fn sp(&self) -> u32 {
        if self.supervisor() {
            self.ssp
        } else {
            self.usp
        }
    }

    pub fn set_sp(&mut self, value: u32) {
        if self.supervisor() {
            self.ssp = value;
        } else {
            self.usp = value;
        }
    }

    /// Address register `n` (0 to 7), A7 being the active stack pointer.
    pub fn addr(&self, n: usize) -> u32 {
        if n == 7 { self.sp() } else { self.a[n] }
    }

    pub fn set_addr(&mut self, n: usize, value: u32) {
        if n == 7 {
            self.set_sp(value);
        } else {
            self.a[n] = value;
        }
    }

    pub fn interrupt_mask(&self) -> u8 {
        ((self.sr & sr::IPL_MASK) >> 8) as u8
    }

    /// Writes SR; A7 follows the S bit.
    pub fn set_sr(&mut self, value: u16) {
        self.sr = value & sr::VALID;
    }
}

/// A word access to an odd address. The instruction stops there, and the
/// address error exception starts.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AddressError {
    address: u32,
    write: bool,
    /// Instruction fetch (program space) rather than data
    program: bool,
}

pub(crate) type Result<T> = core::result::Result<T, AddressError>;

/// 68000 core.
#[derive(Debug, Clone, Default)]
pub struct Cpu {
    pub regs: Registers,
    /// Prefetch queue: `prefetch[0]` is the opcode at PC (IR), `prefetch[1]`
    /// the word at PC + 2 (IRC).
    pub prefetch: [u16; 2],
    /// Set by STOP, cleared by an interrupt.
    pub stopped: bool,
    /// Set by a double bus/address fault: only a reset restarts the CPU.
    pub halted: bool,
    cycles: u64,
    ipl: u8,
    /// Level 7 reached since the last level 7 interrupt
    nmi_pending: bool,
    /// Opcode of the instruction being executed, for address error frames
    ir: u16,
}

impl Cpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// Total clocks executed since creation.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Reset: supervisor mode, mask 7, SSP and PC from vectors 0 and 1.
    pub fn reset(&mut self, bus: &mut impl Bus) {
        self.regs.sr = sr::S | sr::IPL_MASK;
        self.stopped = false;
        self.halted = false;
        let result = (|| -> Result<()> {
            self.regs.ssp = self.read_long(bus, 0)?;
            let pc = self.read_long(bus, 4)?;
            self.vector_jump(bus, pc)
        })();
        if result.is_err() {
            self.halted = true;
        }
    }

    /// Level on the IPL pins (0 = no interrupt, 1 to 7).
    pub fn set_ipl(&mut self, level: u8) {
        let level = level & 7;
        // Level 7 cannot be masked, and is taken on its rising edge only
        if level == 7 && self.ipl != 7 {
            self.nmi_pending = true;
        }
        self.ipl = level;
    }

    /// Executes one instruction (or one exception) and returns the number
    /// of clocks consumed.
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let start = self.cycles;
        if self.halted {
            self.idle(bus, 4);
        } else if self.nmi_pending || (self.ipl < 7 && self.ipl > self.regs.interrupt_mask()) {
            let level = if self.nmi_pending { 7 } else { self.ipl };
            self.nmi_pending = false;
            self.interrupt(bus, level);
        } else if self.stopped {
            self.idle(bus, 4);
        } else {
            let trace = self.regs.sr & sr::T != 0;
            self.ir = self.prefetch[0];
            let instruction = decode(self.ir);
            let mut result = self.execute(bus, instruction);
            if result.is_ok() && trace {
                // Trace exception after the instruction, to the next one
                self.idle(bus, 4);
                let pc = self.regs.pc;
                result = self.exception(bus, vector::TRACE, pc);
            }
            if let Err(error) = result {
                self.address_error(bus, error);
            }
        }
        (self.cycles - start) as u32
    }

    /// Interrupt: 6 internal clocks, the acknowledge cycle, 4 more, then the
    /// usual exception frame (44 clocks with an autovector).
    fn interrupt(&mut self, bus: &mut impl Bus, level: u8) {
        self.stopped = false;
        self.idle(bus, 6);
        let vector = bus.interrupt_ack(level);
        self.idle(bus, 8);
        let pc = self.regs.pc;
        let result = self.exception_with_mask(bus, vector, pc, Some(level));
        if let Err(error) = result {
            self.address_error(bus, error);
        }
    }

    /// Group 1/2 exception processing: supervisor mode, trace off, push PC
    /// and SR (6 bytes), load PC from the vector, refill the prefetch queue.
    /// The caller spends the internal cycles that come before.
    pub(crate) fn exception(
        &mut self,
        bus: &mut impl Bus,
        vector: u8,
        return_pc: u32,
    ) -> Result<()> {
        self.exception_with_mask(bus, vector, return_pc, None)
    }

    /// Exception frame; an interrupt also raises the mask to its level.
    fn exception_with_mask(
        &mut self,
        bus: &mut impl Bus,
        vector: u8,
        return_pc: u32,
        level: Option<u8>,
    ) -> Result<()> {
        let old_sr = self.regs.sr;
        self.regs.sr = (old_sr | sr::S) & !sr::T;
        if let Some(level) = level {
            self.regs.sr = (self.regs.sr & !sr::IPL_MASK) | (u16::from(level) << 8);
        }
        let sp = self.regs.ssp.wrapping_sub(6);
        self.regs.ssp = sp;
        // Order of the real CPU: PC low, SR, PC high
        self.write_word(bus, sp.wrapping_add(4), return_pc as u16)?;
        self.write_word(bus, sp, old_sr)?;
        self.write_word(bus, sp.wrapping_add(2), (return_pc >> 16) as u16)?;
        let target = self.read_long(bus, u32::from(vector) * 4)?;
        self.vector_jump(bus, target)
    }

    /// Group 0 exception after an odd word access: 14-byte frame with the
    /// access type, the address, the opcode, SR and PC. A second fault
    /// while doing so halts the CPU.
    /// Jump to an exception handler: 2 internal clocks between the fetches.
    fn vector_jump(&mut self, bus: &mut impl Bus, target: u32) -> Result<()> {
        self.regs.pc = target;
        self.prefetch[0] = self.read_program(bus, target)?;
        self.idle(bus, 2);
        self.prefetch[1] = self.read_program(bus, target.wrapping_add(2))?;
        Ok(())
    }

    fn address_error(&mut self, bus: &mut impl Bus, error: AddressError) {
        self.idle(bus, 4);
        let old_sr = self.regs.sr;
        let pc = self.regs.pc;
        // Function code: supervisor (4) or user (0), program (2) or data (1).
        // The upper bits repeat the opcode.
        let space = if error.program { 2 } else { 1 };
        let mode = if self.regs.supervisor() { 4 } else { 0 };
        let read = if error.write { 0 } else { 0x10 };
        // Bit 3 is set for a fetch from program space
        let program = if error.program { 0x08 } else { 0 };
        let status = (self.ir & 0xffe0) | read | program | mode | space;
        self.regs.sr = (old_sr | sr::S) & !sr::T;
        let sp = self.regs.ssp.wrapping_sub(14);
        self.regs.ssp = sp;
        let result = (|| -> Result<()> {
            // Order of the real CPU
            self.write_word(bus, sp.wrapping_add(12), pc as u16)?;
            self.write_word(bus, sp.wrapping_add(8), old_sr)?;
            self.write_word(bus, sp.wrapping_add(10), (pc >> 16) as u16)?;
            self.write_word(bus, sp.wrapping_add(6), self.ir)?;
            self.write_word(bus, sp.wrapping_add(4), error.address as u16)?;
            self.write_word(bus, sp, status)?;
            self.write_word(bus, sp.wrapping_add(2), (error.address >> 16) as u16)?;
            let target = self.read_long(bus, u32::from(vector::ADDRESS_ERROR) * 4)?;
            self.vector_jump(bus, target)
        })();
        if result.is_err() {
            self.halted = true;
        }
    }
}

impl<B: Bus> cpu_bus::Cpu<B> for Cpu {
    fn reset(&mut self, bus: &mut B) {
        Cpu::reset(self, bus);
    }

    fn step(&mut self, bus: &mut B) -> u32 {
        Cpu::step(self, bus)
    }

    fn cycles(&self) -> u64 {
        self.cycles
    }
}
