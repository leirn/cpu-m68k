//! Reset, interrupts, STOP, trace and the exceptions that SingleStepTests
//! does not cover (user mode, illegal opcodes).

use cpu_m68k::cpu_bus::Bus16;
use cpu_m68k::{Bus, Cpu, sr};

const STACK: u32 = 0x1000;
const START: u32 = 0x400;

struct Machine {
    ram: Vec<u8>,
    clocks: u32,
    acknowledged: Vec<u8>,
}

impl Bus16 for Machine {
    fn read_byte(&mut self, addr: u32) -> u8 {
        self.ram[addr as usize & 0xffff]
    }
    fn read_word(&mut self, addr: u32) -> u16 {
        let a = addr as usize & 0xffff;
        u16::from_be_bytes([self.ram[a], self.ram[a + 1]])
    }
    fn write_byte(&mut self, addr: u32, value: u8) {
        self.ram[addr as usize & 0xffff] = value;
    }
    fn write_word(&mut self, addr: u32, value: u16) {
        let a = addr as usize & 0xffff;
        self.ram[a..a + 2].copy_from_slice(&value.to_be_bytes());
    }
    fn tick(&mut self, cycles: u32) {
        self.clocks += cycles;
    }
}

impl Bus for Machine {
    fn interrupt_ack(&mut self, level: u8) -> u8 {
        self.acknowledged.push(level);
        24 + level
    }
}

impl Machine {
    /// Program at START; every vector points to a handler at 0x800 + 4 * n
    /// made of a NOP, the reset vectors excepted.
    fn new(program: &[u16]) -> Self {
        let mut machine = Machine {
            ram: vec![0; 0x10000],
            clocks: 0,
            acknowledged: Vec::new(),
        };
        machine.write_long(0, STACK);
        machine.write_long(4, START);
        for vector in 2..64 {
            machine.write_long(vector * 4, 0x800 + vector * 4);
        }
        for (i, word) in program.iter().enumerate() {
            machine.write_word(START + 2 * i as u32, *word);
        }
        machine
    }

    fn write_long(&mut self, addr: u32, value: u32) {
        self.write_word(addr, (value >> 16) as u16);
        self.write_word(addr + 2, value as u16);
    }

    fn read_long(&mut self, addr: u32) -> u32 {
        (u32::from(self.read_word(addr)) << 16) | u32::from(self.read_word(addr + 2))
    }
}

fn boot(program: &[u16]) -> (Cpu, Machine) {
    let mut machine = Machine::new(program);
    let mut cpu = Cpu::new();
    cpu.reset(&mut machine);
    (cpu, machine)
}

const NOP: u16 = 0x4e71;

#[test]
fn reset_loads_the_stack_and_the_program_counter() {
    let (cpu, machine) = boot(&[NOP, NOP]);
    assert_eq!(cpu.regs.ssp, STACK);
    assert_eq!(cpu.regs.pc, START);
    assert_eq!(cpu.prefetch, [NOP, NOP]);
    assert_eq!(cpu.regs.sr, sr::S | sr::IPL_MASK);
    // Two long reads, then the two prefetches with 2 clocks between them
    assert_eq!(machine.clocks, 4 * 4 + 2 + 2 * 4);
}

#[test]
fn interrupt_above_the_mask_uses_an_autovector() {
    let (mut cpu, mut machine) = boot(&[NOP, NOP, NOP]);
    cpu.regs.sr = sr::S; // mask 0
    cpu.step(&mut machine);
    cpu.set_ipl(4);
    let clocks = cpu.step(&mut machine);
    assert_eq!(clocks, 44);
    assert_eq!(machine.acknowledged, [4]);
    assert_eq!(cpu.regs.pc, 0x800 + 28 * 4);
    assert_eq!(cpu.regs.interrupt_mask(), 4);
    // Frame: SR then the return address, the next instruction
    let sp = cpu.regs.ssp;
    assert_eq!(sp, STACK - 6);
    assert_eq!(machine.read_word(sp), sr::S);
    assert_eq!(machine.read_long(sp + 2), START + 2);
}

#[test]
fn interrupt_at_or_below_the_mask_waits() {
    let (mut cpu, mut machine) = boot(&[NOP, NOP, NOP]);
    cpu.regs.sr = sr::S | (4 << 8);
    cpu.set_ipl(4);
    cpu.step(&mut machine);
    assert!(machine.acknowledged.is_empty());
    assert_eq!(cpu.regs.pc, START + 2);
}

#[test]
fn level_7_is_taken_once_per_edge() {
    let (mut cpu, mut machine) = boot(&[NOP, NOP, NOP, NOP]);
    cpu.set_ipl(7); // mask is 7 after reset
    cpu.step(&mut machine);
    assert_eq!(machine.acknowledged, [7]);
    // Held: the handler runs
    cpu.step(&mut machine);
    assert_eq!(machine.acknowledged, [7]);
    // A new edge interrupts again
    cpu.set_ipl(0);
    cpu.set_ipl(7);
    cpu.step(&mut machine);
    assert_eq!(machine.acknowledged, [7, 7]);
}

#[test]
fn stop_waits_for_an_interrupt() {
    // STOP #$2000: supervisor, mask 0
    let (mut cpu, mut machine) = boot(&[0x4e72, 0x2000, NOP]);
    cpu.step(&mut machine);
    assert!(cpu.stopped);
    assert_eq!(cpu.regs.sr, sr::S);
    for _ in 0..3 {
        assert_eq!(cpu.step(&mut machine), 4);
    }
    cpu.set_ipl(2);
    cpu.step(&mut machine);
    assert!(!cpu.stopped);
    assert_eq!(cpu.regs.pc, 0x800 + 26 * 4);
    // Returns after STOP
    assert_eq!(machine.read_long(cpu.regs.ssp + 2), START + 4);
}

#[test]
fn privileged_instruction_in_user_mode() {
    // MOVE #$2700,SR
    let (mut cpu, mut machine) = boot(&[0x46fc, 0x2700]);
    cpu.regs.sr = 0;
    cpu.regs.usp = 0x2000;
    cpu.step(&mut machine);
    assert_eq!(cpu.regs.pc, 0x800 + 8 * 4);
    assert!(cpu.regs.supervisor());
    // Return address: the faulting instruction
    assert_eq!(machine.read_long(cpu.regs.ssp + 2), START);
    assert_eq!(machine.read_word(cpu.regs.ssp), 0);
}

#[test]
fn illegal_and_line_a_f() {
    for (opcode, vector) in [(0x4afc, 4), (0xa123, 10), (0xf456, 11)] {
        let (mut cpu, mut machine) = boot(&[opcode]);
        cpu.step(&mut machine);
        assert_eq!(cpu.regs.pc, 0x800 + vector * 4, "opcode {opcode:#06x}");
        assert_eq!(machine.read_long(cpu.regs.ssp + 2), START);
    }
}

#[test]
fn trace_after_each_instruction() {
    let (mut cpu, mut machine) = boot(&[NOP, NOP]);
    cpu.regs.sr |= sr::T;
    cpu.step(&mut machine);
    assert_eq!(cpu.regs.pc, 0x800 + 9 * 4);
    assert_eq!(cpu.regs.sr & sr::T, 0);
    assert_eq!(machine.read_long(cpu.regs.ssp + 2), START + 2);
}

#[test]
fn double_fault_halts() {
    // Odd stack: the address error frame cannot be written
    let (mut cpu, mut machine) = boot(&[0x3010]); // MOVE.w (A0),D0
    cpu.regs.a[0] = 0x1001;
    cpu.regs.ssp = 0x3001;
    cpu.step(&mut machine);
    assert!(cpu.halted);
    assert_eq!(cpu.step(&mut machine), 4);
}
