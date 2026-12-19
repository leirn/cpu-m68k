//! 68000 opcode decoding from a declarative list of patterns.
//!
//! Each pattern is a mask, a value and a decoder. The decoder extracts the
//! fields and checks the addressing modes the instruction accepts; when it
//! refuses (returns `None`), the next pattern of the same line is tried.
//! That is how overlapping encodings are told apart: ADDX lives where
//! `ADD Dn,<ea>` would have Dn or An as destination, which ADD refuses.
//!
//! Patterns are grouped by line (the top 4 bits of the opcode). The same
//! list can later fill a 65536-entry table, without changing the decoders.

use crate::instruction::ea_class::*;
use crate::instruction::*;

struct Pattern {
    mask: u16,
    value: u16,
    decode: fn(u16) -> Option<Instruction>,
}

const fn pattern(mask: u16, value: u16, decode: fn(u16) -> Option<Instruction>) -> Pattern {
    Pattern {
        mask,
        value,
        decode,
    }
}

/// Decodes a 16-bit opcode. Undefined opcodes give [`Instruction::Illegal`],
/// [`Instruction::LineA`] or [`Instruction::LineF`].
pub fn decode(opcode: u16) -> Instruction {
    let patterns: &[Pattern] = match opcode >> 12 {
        0x0 => LINE_0,
        0x1..=0x3 => LINE_MOVE,
        0x4 => LINE_4,
        0x5 => LINE_5,
        0x6 => LINE_6,
        0x7 => LINE_7,
        0x8 => LINE_8,
        0x9 => LINE_9,
        0xa => return Instruction::LineA,
        0xb => LINE_B,
        0xc => LINE_C,
        0xd => LINE_D,
        0xe => LINE_E,
        _ => return Instruction::LineF,
    };
    patterns
        .iter()
        .filter(|p| opcode & p.mask == p.value)
        .find_map(|p| (p.decode)(opcode))
        .unwrap_or(Instruction::Illegal)
}

// ---------------------------------------------------------------- Fields

/// Effective address in bits 5-0, if its mode is in `classes`.
fn ea(opcode: u16, classes: u16) -> Option<Ea> {
    ea_fields((opcode >> 3) & 7, opcode & 7, classes)
}

fn ea_fields(mode: u16, reg: u16, classes: u16) -> Option<Ea> {
    let ea = Ea::from_fields(mode, reg)?;
    (ea.class_bit() & classes != 0).then_some(ea)
}

/// Size in bits 7-6: 00 byte, 01 word, 10 long.
fn size(opcode: u16) -> Option<Size> {
    match (opcode >> 6) & 3 {
        0 => Some(Size::Byte),
        1 => Some(Size::Word),
        2 => Some(Size::Long),
        _ => None,
    }
}

/// Bits 11-9: usually a register.
fn reg_high(opcode: u16) -> u8 {
    ((opcode >> 9) & 7) as u8
}

/// Bits 2-0: usually a register.
fn reg_low(opcode: u16) -> u8 {
    (opcode & 7) as u8
}

/// Bits 11-8: condition code.
fn cond(opcode: u16) -> u8 {
    ((opcode >> 8) & 0xf) as u8
}

/// Byte operations cannot use An as source.
fn no_byte_address_reg(size: Size, ea: Ea) -> Option<()> {
    (size != Size::Byte || !matches!(ea, Ea::AddrReg(_))).then_some(())
}

// ---------------------------------------------------------------- Line 0
// Immediate operations, bit operations, MOVEP

const LINE_0: &[Pattern] = &[
    pattern(0xffff, 0x003c, |_| {
        Some(Instruction::ImmediateToCcr { op: StatusOp::Or })
    }),
    pattern(0xffff, 0x007c, |_| {
        Some(Instruction::ImmediateToSr { op: StatusOp::Or })
    }),
    pattern(0xffff, 0x023c, |_| {
        Some(Instruction::ImmediateToCcr { op: StatusOp::And })
    }),
    pattern(0xffff, 0x027c, |_| {
        Some(Instruction::ImmediateToSr { op: StatusOp::And })
    }),
    pattern(0xffff, 0x0a3c, |_| {
        Some(Instruction::ImmediateToCcr { op: StatusOp::Eor })
    }),
    pattern(0xffff, 0x0a7c, |_| {
        Some(Instruction::ImmediateToSr { op: StatusOp::Eor })
    }),
    pattern(0xff00, 0x0000, |op| immediate(op, ImmediateOp::Or)),
    pattern(0xff00, 0x0200, |op| immediate(op, ImmediateOp::And)),
    pattern(0xff00, 0x0400, |op| immediate(op, ImmediateOp::Sub)),
    pattern(0xff00, 0x0600, |op| immediate(op, ImmediateOp::Add)),
    pattern(0xff00, 0x0a00, |op| immediate(op, ImmediateOp::Eor)),
    pattern(0xff00, 0x0c00, |op| immediate(op, ImmediateOp::Cmp)),
    // BTST #n accepts PC-relative modes, the others do not
    pattern(0xffc0, 0x0800, |op| {
        bit(op, BitOp::Test, BitNumber::Immediate, DATA & !IMMEDIATE_BIT)
    }),
    pattern(0xffc0, 0x0840, |op| {
        bit(op, BitOp::Change, BitNumber::Immediate, DATA_ALTERABLE)
    }),
    pattern(0xffc0, 0x0880, |op| {
        bit(op, BitOp::Clear, BitNumber::Immediate, DATA_ALTERABLE)
    }),
    pattern(0xffc0, 0x08c0, |op| {
        bit(op, BitOp::Set, BitNumber::Immediate, DATA_ALTERABLE)
    }),
    // BTST Dn even accepts an immediate destination
    pattern(0xf1c0, 0x0100, |op| {
        bit(op, BitOp::Test, BitNumber::Register(reg_high(op)), DATA)
    }),
    pattern(0xf1c0, 0x0140, |op| {
        bit(
            op,
            BitOp::Change,
            BitNumber::Register(reg_high(op)),
            DATA_ALTERABLE,
        )
    }),
    pattern(0xf1c0, 0x0180, |op| {
        bit(
            op,
            BitOp::Clear,
            BitNumber::Register(reg_high(op)),
            DATA_ALTERABLE,
        )
    }),
    pattern(0xf1c0, 0x01c0, |op| {
        bit(
            op,
            BitOp::Set,
            BitNumber::Register(reg_high(op)),
            DATA_ALTERABLE,
        )
    }),
    // MOVEP: where the dynamic bit operations would take An
    pattern(0xf138, 0x0108, |op| {
        Some(Instruction::Movep {
            size: if op & 0x0040 != 0 {
                Size::Long
            } else {
                Size::Word
            },
            to_memory: op & 0x0080 != 0,
            data_reg: reg_high(op),
            addr_reg: reg_low(op),
        })
    }),
];

/// The immediate mode, excluded from BTST #n.
const IMMEDIATE_BIT: u16 = 1 << 11;

fn immediate(opcode: u16, op: ImmediateOp) -> Option<Instruction> {
    Some(Instruction::Immediate {
        op,
        size: size(opcode)?,
        ea: ea(opcode, DATA_ALTERABLE)?,
    })
}

fn bit(opcode: u16, op: BitOp, bit: BitNumber, classes: u16) -> Option<Instruction> {
    Some(Instruction::Bit {
        op,
        bit,
        ea: ea(opcode, classes)?,
    })
}

// ---------------------------------------------------------------- Lines 1-3
// MOVE.b (1), MOVE.l (2), MOVE.w (3), MOVEA

const LINE_MOVE: &[Pattern] = &[
    pattern(0xc1c0, 0x0040, |op| {
        let size = move_size(op)?;
        if size == Size::Byte {
            return None;
        }
        Some(Instruction::Movea {
            size,
            src: ea(op, ALL)?,
            reg: reg_high(op),
        })
    }),
    pattern(0xc000, 0x0000, |op| {
        let size = move_size(op)?;
        let src = ea(op, ALL)?;
        no_byte_address_reg(size, src)?;
        // The destination fields are swapped: register then mode
        let dst = ea_fields((op >> 6) & 7, (op >> 9) & 7, DATA_ALTERABLE)?;
        Some(Instruction::Move { size, src, dst })
    }),
];

fn move_size(opcode: u16) -> Option<Size> {
    match opcode >> 12 {
        1 => Some(Size::Byte),
        2 => Some(Size::Long),
        3 => Some(Size::Word),
        _ => None,
    }
}

// ---------------------------------------------------------------- Line 4
// Miscellaneous

const LINE_4: &[Pattern] = &[
    pattern(0xffc0, 0x40c0, |op| {
        Some(Instruction::MoveFromSr {
            ea: ea(op, DATA_ALTERABLE)?,
        })
    }),
    pattern(0xffc0, 0x44c0, |op| {
        Some(Instruction::MoveToCcr { ea: ea(op, DATA)? })
    }),
    pattern(0xffc0, 0x46c0, |op| {
        Some(Instruction::MoveToSr { ea: ea(op, DATA)? })
    }),
    pattern(0xff00, 0x4000, |op| unary(op, UnaryOp::Negx)),
    pattern(0xff00, 0x4200, |op| unary(op, UnaryOp::Clr)),
    pattern(0xff00, 0x4400, |op| unary(op, UnaryOp::Neg)),
    pattern(0xff00, 0x4600, |op| unary(op, UnaryOp::Not)),
    pattern(0xff00, 0x4a00, |op| unary(op, UnaryOp::Tst)),
    pattern(0xffc0, 0x4800, |op| unary_byte(op, UnaryOp::Nbcd)),
    pattern(0xffc0, 0x4ac0, |op| unary_byte(op, UnaryOp::Tas)),
    pattern(0xf1c0, 0x4180, |op| {
        Some(Instruction::Chk {
            ea: ea(op, DATA)?,
            reg: reg_high(op),
        })
    }),
    pattern(0xf1c0, 0x41c0, |op| {
        Some(Instruction::Lea {
            ea: ea(op, CONTROL)?,
            reg: reg_high(op),
        })
    }),
    pattern(0xfff8, 0x4840, |op| {
        Some(Instruction::Swap { reg: reg_low(op) })
    }),
    pattern(0xffc0, 0x4840, |op| {
        Some(Instruction::Pea {
            ea: ea(op, CONTROL)?,
        })
    }),
    pattern(0xfff8, 0x4880, |op| {
        Some(Instruction::Ext {
            size: Size::Word,
            reg: reg_low(op),
        })
    }),
    pattern(0xfff8, 0x48c0, |op| {
        Some(Instruction::Ext {
            size: Size::Long,
            reg: reg_low(op),
        })
    }),
    pattern(0xff80, 0x4880, |op| movem(op, false, MOVEM_TO_MEMORY)),
    pattern(0xff80, 0x4c80, |op| movem(op, true, MOVEM_TO_REGISTERS)),
    pattern(0xfff0, 0x4e40, |op| {
        Some(Instruction::Trap {
            vector: (op & 0xf) as u8,
        })
    }),
    pattern(0xfff8, 0x4e50, |op| {
        Some(Instruction::Link { reg: reg_low(op) })
    }),
    pattern(0xfff8, 0x4e58, |op| {
        Some(Instruction::Unlk { reg: reg_low(op) })
    }),
    pattern(0xfff0, 0x4e60, |op| {
        Some(Instruction::MoveUsp {
            to_usp: op & 0x0008 == 0,
            reg: reg_low(op),
        })
    }),
    pattern(0xffff, 0x4e70, |_| Some(Instruction::Reset)),
    pattern(0xffff, 0x4e71, |_| Some(Instruction::Nop)),
    pattern(0xffff, 0x4e72, |_| Some(Instruction::Stop)),
    pattern(0xffff, 0x4e73, |_| Some(Instruction::Rte)),
    pattern(0xffff, 0x4e75, |_| Some(Instruction::Rts)),
    pattern(0xffff, 0x4e76, |_| Some(Instruction::Trapv)),
    pattern(0xffff, 0x4e77, |_| Some(Instruction::Rtr)),
    pattern(0xffc0, 0x4e80, |op| {
        Some(Instruction::Jsr {
            ea: ea(op, CONTROL)?,
        })
    }),
    pattern(0xffc0, 0x4ec0, |op| {
        Some(Instruction::Jmp {
            ea: ea(op, CONTROL)?,
        })
    }),
];

fn unary(opcode: u16, op: UnaryOp) -> Option<Instruction> {
    Some(Instruction::Unary {
        op,
        size: size(opcode)?,
        ea: ea(opcode, DATA_ALTERABLE)?,
    })
}

fn unary_byte(opcode: u16, op: UnaryOp) -> Option<Instruction> {
    Some(Instruction::Unary {
        op,
        size: Size::Byte,
        ea: ea(opcode, DATA_ALTERABLE)?,
    })
}

fn movem(opcode: u16, to_registers: bool, classes: u16) -> Option<Instruction> {
    Some(Instruction::Movem {
        size: if opcode & 0x0040 != 0 {
            Size::Long
        } else {
            Size::Word
        },
        to_registers,
        ea: ea(opcode, classes)?,
    })
}

// ---------------------------------------------------------------- Line 5
// ADDQ, SUBQ, Scc, DBcc

const LINE_5: &[Pattern] = &[
    pattern(0xf0f8, 0x50c8, |op| {
        Some(Instruction::DecrementBranch {
            cond: cond(op),
            reg: reg_low(op),
        })
    }),
    pattern(0xf0c0, 0x50c0, |op| {
        Some(Instruction::Set {
            cond: cond(op),
            ea: ea(op, DATA_ALTERABLE)?,
        })
    }),
    pattern(0xf000, 0x5000, |op| {
        let size = size(op)?;
        let ea = ea(op, ALTERABLE)?;
        no_byte_address_reg(size, ea)?;
        let data = reg_high(op);
        Some(Instruction::Quick {
            add: op & 0x0100 == 0,
            size,
            data: if data == 0 { 8 } else { data },
            ea,
        })
    }),
];

// ---------------------------------------------------------------- Lines 6-7
// Bcc, BRA, BSR; MOVEQ

const LINE_6: &[Pattern] = &[
    pattern(0xff00, 0x6100, |op| {
        Some(Instruction::Bsr {
            displacement: op as u8 as i8,
        })
    }),
    pattern(0xf000, 0x6000, |op| {
        // Condition 1 (F) is BSR
        if cond(op) == 1 {
            return None;
        }
        Some(Instruction::Branch {
            cond: cond(op),
            displacement: op as u8 as i8,
        })
    }),
];

const LINE_7: &[Pattern] = &[pattern(0xf100, 0x7000, |op| {
    Some(Instruction::Moveq {
        data: op as u8 as i8,
        reg: reg_high(op),
    })
})];

// ---------------------------------------------------------------- Lines 8, 9, B, C, D
// OR, SUB, CMP/EOR, AND, ADD and their neighbours

const LINE_8: &[Pattern] = &[
    pattern(0xf1c0, 0x80c0, |op| divide_multiply(op, false, true)),
    pattern(0xf1c0, 0x81c0, |op| divide_multiply(op, true, true)),
    pattern(0xf1f0, 0x8100, |op| {
        extend(op, ExtendOp::Sbcd, Some(Size::Byte))
    }),
    pattern(0xf000, 0x8000, |op| binary(op, BinaryOp::Or, DATA)),
];

const LINE_9: &[Pattern] = &[
    pattern(0xf0c0, 0x90c0, |op| address(op, AddressOp::Sub)),
    pattern(0xf130, 0x9100, |op| extend(op, ExtendOp::Subx, size(op))),
    pattern(0xf000, 0x9000, |op| binary(op, BinaryOp::Sub, ALL)),
];

const LINE_B: &[Pattern] = &[
    pattern(0xf0c0, 0xb0c0, |op| address(op, AddressOp::Cmp)),
    pattern(0xf138, 0xb108, |op| {
        Some(Instruction::Cmpm {
            size: size(op)?,
            src: reg_low(op),
            dst: reg_high(op),
        })
    }),
    pattern(0xf100, 0xb100, |op| {
        Some(Instruction::Binary {
            op: BinaryOp::Eor,
            size: size(op)?,
            ea: ea(op, DATA_ALTERABLE)?,
            reg: reg_high(op),
            to_ea: true,
        })
    }),
    pattern(0xf100, 0xb000, |op| binary(op, BinaryOp::Cmp, ALL)),
];

const LINE_C: &[Pattern] = &[
    pattern(0xf1c0, 0xc0c0, |op| divide_multiply(op, false, false)),
    pattern(0xf1c0, 0xc1c0, |op| divide_multiply(op, true, false)),
    pattern(0xf1f0, 0xc100, |op| {
        extend(op, ExtendOp::Abcd, Some(Size::Byte))
    }),
    pattern(0xf1f8, 0xc140, |op| exchange(op, ExchangeMode::DataData)),
    pattern(0xf1f8, 0xc148, |op| exchange(op, ExchangeMode::AddrAddr)),
    pattern(0xf1f8, 0xc188, |op| exchange(op, ExchangeMode::DataAddr)),
    pattern(0xf000, 0xc000, |op| binary(op, BinaryOp::And, DATA)),
];

const LINE_D: &[Pattern] = &[
    pattern(0xf0c0, 0xd0c0, |op| address(op, AddressOp::Add)),
    pattern(0xf130, 0xd100, |op| extend(op, ExtendOp::Addx, size(op))),
    pattern(0xf000, 0xd000, |op| binary(op, BinaryOp::Add, ALL)),
];

/// `op <ea>,Dn` (source in `source_classes`) or `op Dn,<ea>` (memory
/// alterable destination), depending on bit 8.
fn binary(opcode: u16, op: BinaryOp, source_classes: u16) -> Option<Instruction> {
    let size = size(opcode)?;
    let to_ea = opcode & 0x0100 != 0;
    let ea = ea(
        opcode,
        if to_ea {
            MEMORY_ALTERABLE
        } else {
            source_classes
        },
    )?;
    no_byte_address_reg(size, ea)?;
    Some(Instruction::Binary {
        op,
        size,
        ea,
        reg: reg_high(opcode),
        to_ea,
    })
}

/// ADDA, SUBA, CMPA: size in bit 8.
fn address(opcode: u16, op: AddressOp) -> Option<Instruction> {
    Some(Instruction::Address {
        op,
        size: if opcode & 0x0100 != 0 {
            Size::Long
        } else {
            Size::Word
        },
        ea: ea(opcode, ALL)?,
        reg: reg_high(opcode),
    })
}

/// ADDX, SUBX, ABCD, SBCD: Dy,Dx or -(Ay),-(Ax) depending on bit 3.
fn extend(opcode: u16, op: ExtendOp, size: Option<Size>) -> Option<Instruction> {
    Some(Instruction::Extend {
        op,
        size: size?,
        memory: opcode & 0x0008 != 0,
        src: reg_low(opcode),
        dst: reg_high(opcode),
    })
}

fn divide_multiply(opcode: u16, signed: bool, divide: bool) -> Option<Instruction> {
    let ea = ea(opcode, DATA)?;
    let reg = reg_high(opcode);
    Some(if divide {
        Instruction::Divide { signed, ea, reg }
    } else {
        Instruction::Multiply { signed, ea, reg }
    })
}

fn exchange(opcode: u16, mode: ExchangeMode) -> Option<Instruction> {
    Some(Instruction::Exchange {
        mode,
        rx: reg_high(opcode),
        ry: reg_low(opcode),
    })
}

// ---------------------------------------------------------------- Line E
// Shifts and rotations

const LINE_E: &[Pattern] = &[
    // Memory: one bit, word only; bit 11 set is a 68020 bit field
    pattern(0xf8c0, 0xe0c0, |op| {
        Some(Instruction::ShiftMemory {
            op: shift_op((op >> 9) & 3),
            left: op & 0x0100 != 0,
            ea: ea(op, MEMORY_ALTERABLE)?,
        })
    }),
    pattern(0xf000, 0xe000, |op| {
        let count = reg_high(op);
        Some(Instruction::ShiftRegister {
            op: shift_op((op >> 3) & 3),
            left: op & 0x0100 != 0,
            size: size(op)?,
            count: if op & 0x0020 != 0 {
                ShiftCount::Register(count)
            } else {
                ShiftCount::Immediate(if count == 0 { 8 } else { count })
            },
            reg: reg_low(op),
        })
    }),
];

fn shift_op(bits: u16) -> ShiftOp {
    match bits {
        0 => ShiftOp::Arithmetic,
        1 => ShiftOp::Logical,
        2 => ShiftOp::RotateExtend,
        _ => ShiftOp::Rotate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every opcode is accepted by at most one pattern: the list does not
    /// depend on the order of its patterns.
    #[test]
    fn patterns_do_not_overlap() {
        let lines: [&[Pattern]; 12] = [
            LINE_0, LINE_MOVE, LINE_4, LINE_5, LINE_6, LINE_7, LINE_8, LINE_9, LINE_B, LINE_C,
            LINE_D, LINE_E,
        ];
        for opcode in 0..=u16::MAX {
            let matches = lines
                .iter()
                .flat_map(|line| line.iter())
                .filter(|p| opcode & p.mask == p.value && (p.decode)(opcode).is_some())
                .count();
            assert!(
                matches <= 1,
                "opcode {opcode:#06x} matches {matches} patterns"
            );
        }
    }

    #[test]
    fn a_few_opcodes() {
        assert_eq!(decode(0x4e71), Instruction::Nop);
        assert_eq!(decode(0x7eff), Instruction::Moveq { data: -1, reg: 7 });
        assert_eq!(decode(0x4afc), Instruction::Illegal);
        assert_eq!(decode(0xa000), Instruction::LineA);
        assert_eq!(decode(0xf000), Instruction::LineF);
        // ADDX, where ADD Dn,<ea> would take a data register
        assert_eq!(
            decode(0xd141),
            Instruction::Extend {
                op: ExtendOp::Addx,
                size: Size::Word,
                memory: false,
                src: 1,
                dst: 0,
            }
        );
    }
}
