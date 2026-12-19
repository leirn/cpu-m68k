use crate::Bus;
use crate::decode::decode;
use crate::instruction::Instruction;

/// Status register bits.
pub mod sr {
    pub const C: u16 = 1 << 0;
    pub const V: u16 = 1 << 1;
    pub const Z: u16 = 1 << 2;
    pub const N: u16 = 1 << 3;
    pub const X: u16 = 1 << 4;
    /// Interrupt priority mask (bits 8 to 10).
    pub const IPL_MASK: u16 = 0b111 << 8;
    /// Supervisor mode.
    pub const S: u16 = 1 << 13;
    /// Trace mode.
    pub const T: u16 = 1 << 15;
    /// Bits that exist on the 68000.
    pub const VALID: u16 = T | S | IPL_MASK | X | N | Z | V | C;
}

const ADDRESS_MASK: u32 = 0x00FF_FFFF;
const VECTOR_PRIVILEGE_VIOLATION: u8 = 8;

/// Programmer-visible registers. A7 is not stored directly: it is USP or
/// SSP depending on the S bit (see [`Registers::sp`]).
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
}

/// 68000 core.
#[derive(Debug, Clone, Default)]
pub struct Cpu {
    pub regs: Registers,
    /// Prefetch queue: `prefetch[0]` is the word at PC (next opcode or
    /// extension word), `prefetch[1]` the word at PC + 2.
    pub prefetch: [u16; 2],
    /// Set by STOP, cleared by an interrupt.
    pub stopped: bool,
    cycles: u64,
    ipl: u8,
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
        self.regs.ssp = self.read_long(bus, 0);
        self.regs.pc = self.read_long(bus, 4);
        self.fill_prefetch(bus);
        self.stopped = false;
    }

    /// Level on the IPL pins (0 = no interrupt, 1 to 7).
    pub fn set_ipl(&mut self, level: u8) {
        self.ipl = level & 7;
    }

    /// Executes one instruction (or one exception) and returns the number
    /// of clocks consumed.
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let start = self.cycles;
        // TODO: level 7 is edge-triggered; holding it must not loop.
        if self.ipl > self.regs.interrupt_mask() || self.ipl == 7 {
            self.interrupt(bus, self.ipl);
        } else if self.stopped {
            self.idle(bus, 4);
        } else {
            let instr_pc = self.regs.pc;
            let opcode = self.next_word(bus);
            self.execute(bus, opcode, instr_pc);
        }
        // TODO: trace exception when T was set at the start of the step.
        (self.cycles - start) as u32
    }

    fn execute(&mut self, bus: &mut impl Bus, opcode: u16, instr_pc: u32) {
        match decode(opcode) {
            Instruction::Nop => {}
            Instruction::Stop => {
                if !self.regs.supervisor() {
                    self.exception(bus, VECTOR_PRIVILEGE_VIOLATION, instr_pc);
                    return;
                }
                let value = self.next_word(bus);
                self.regs.sr = value & sr::VALID;
                self.stopped = true;
            }
            Instruction::Moveq { data, reg } => {
                let value = data as i32 as u32;
                self.regs.d[usize::from(reg)] = value;
                self.set_nz_clear_vc(value == 0, value & 0x8000_0000 != 0);
            }
            instruction => {
                unimplemented!("68000 {instruction:?} (opcode {opcode:#06x}) at {instr_pc:#08x}")
            }
        }
    }

    fn interrupt(&mut self, bus: &mut impl Bus, level: u8) {
        self.stopped = false;
        let vector = bus.interrupt_ack(level);
        // TODO: real timing of the acknowledge cycle.
        self.exception(bus, vector, self.regs.pc);
        self.regs.sr = (self.regs.sr & !sr::IPL_MASK) | (u16::from(level) << 8);
    }

    /// Group 1/2 exception processing: switch to supervisor, push PC and
    /// SR, load PC from the vector table and refill the prefetch queue.
    fn exception(&mut self, bus: &mut impl Bus, vector: u8, return_pc: u32) {
        let old_sr = self.regs.sr;
        self.regs.sr = (old_sr | sr::S) & !sr::T;
        self.push_long(bus, return_pc);
        self.push_word(bus, old_sr);
        self.regs.pc = self.read_long(bus, u32::from(vector) * 4);
        self.fill_prefetch(bus);
    }

    fn set_nz_clear_vc(&mut self, zero: bool, negative: bool) {
        let mut flags = self.regs.sr & !(sr::N | sr::Z | sr::V | sr::C);
        if zero {
            flags |= sr::Z;
        }
        if negative {
            flags |= sr::N;
        }
        self.regs.sr = flags;
    }

    fn idle(&mut self, bus: &mut impl Bus, cycles: u32) {
        self.cycles += u64::from(cycles);
        bus.tick(cycles);
    }

    // TODO: address error (vector 3) on odd word/long accesses.
    fn read_word(&mut self, bus: &mut impl Bus, addr: u32) -> u16 {
        self.idle(bus, 4);
        bus.read_word(addr & ADDRESS_MASK)
    }

    fn read_long(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        let hi = self.read_word(bus, addr);
        let lo = self.read_word(bus, addr.wrapping_add(2));
        (u32::from(hi) << 16) | u32::from(lo)
    }

    fn write_word(&mut self, bus: &mut impl Bus, addr: u32, value: u16) {
        self.idle(bus, 4);
        bus.write_word(addr & ADDRESS_MASK, value);
    }

    fn push_word(&mut self, bus: &mut impl Bus, value: u16) {
        let sp = self.regs.sp().wrapping_sub(2);
        self.regs.set_sp(sp);
        self.write_word(bus, sp, value);
    }

    fn push_long(&mut self, bus: &mut impl Bus, value: u32) {
        // Low word first, as the 68000 does.
        let sp = self.regs.sp().wrapping_sub(4);
        self.regs.set_sp(sp);
        self.write_word(bus, sp.wrapping_add(2), value as u16);
        self.write_word(bus, sp, (value >> 16) as u16);
    }

    /// Consumes the word at the head of the prefetch queue and fetches the
    /// word at PC + 4 to refill it.
    fn next_word(&mut self, bus: &mut impl Bus) -> u16 {
        let word = self.prefetch[0];
        self.prefetch[0] = self.prefetch[1];
        self.prefetch[1] = self.read_word(bus, self.regs.pc.wrapping_add(4));
        self.regs.pc = self.regs.pc.wrapping_add(2);
        word
    }

    /// Reloads both prefetch words after a jump or an exception.
    fn fill_prefetch(&mut self, bus: &mut impl Bus) {
        self.prefetch[0] = self.read_word(bus, self.regs.pc);
        self.prefetch[1] = self.read_word(bus, self.regs.pc.wrapping_add(2));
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
