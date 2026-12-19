//! Checks the decoder against the reference decoding of all 65,536 opcodes
//! published with SingleStepTests (`map/68000.official.json` in
//! <https://github.com/SingleStepTests/680x0>): which opcodes are valid,
//! which instruction they are, and every field (size, registers,
//! addressing modes, quick data, conditions aside).
//!
//! Run `scripts/fetch-test-data.sh` first, then
//! `cargo test --test decode_map -- --ignored`. `DECODE_MAP` overrides the
//! path of the map.

use cpu_m68k::decode;
use cpu_m68k::instruction::*;
use serde_json::Value;
use std::{env, fs};

fn size(size: Size) -> &'static str {
    match size {
        Size::Byte => "b",
        Size::Word => "w",
        Size::Long => "l",
    }
}

fn ea(ea: Ea) -> String {
    match ea {
        Ea::DataReg(r) => format!("D{r}"),
        Ea::AddrReg(r) => format!("A{r}"),
        Ea::Indirect(r) => format!("(A{r})"),
        Ea::PostInc(r) => format!("(A{r})+"),
        Ea::PreDec(r) => format!("-(A{r})"),
        Ea::Disp(r) => format!("(d16, A{r})"),
        Ea::Index(r) => format!("(d8, A{r}, Xn)"),
        Ea::AbsShort => "(xxx).w".into(),
        Ea::AbsLong => "(xxx).l".into(),
        Ea::PcDisp => "(d16, PC)".into(),
        Ea::PcIndex => "(d8, PC, Xn)".into(),
        Ea::Immediate => "#".into(),
    }
}

/// A branch displacement as written in the map: `#` for a 16-bit one.
fn displacement(displacement: i8) -> String {
    if displacement == 0 {
        "#".into()
    } else {
        displacement.to_string()
    }
}

fn shift_name(op: ShiftOp, left: bool) -> String {
    let name = match op {
        ShiftOp::Arithmetic => "AS",
        ShiftOp::Logical => "LS",
        ShiftOp::RotateExtend => "ROX",
        ShiftOp::Rotate => "RO",
    };
    format!("{name}{}", if left { "L" } else { "R" })
}

/// The instruction in the notation of the map.
fn reference(instruction: Instruction) -> String {
    use Instruction::*;
    match instruction {
        Binary {
            op,
            size: s,
            ea: e,
            reg,
            to_ea,
        } => {
            let name = match op {
                BinaryOp::Add => "ADD",
                BinaryOp::Sub => "SUB",
                BinaryOp::And => "AND",
                BinaryOp::Or => "OR",
                BinaryOp::Eor => "EOR",
                BinaryOp::Cmp => "CMP",
            };
            if to_ea {
                format!("{name}.{} D{reg}, {}", size(s), ea(e))
            } else {
                format!("{name}.{} {}, D{reg}", size(s), ea(e))
            }
        }
        Immediate { op, size: s, ea: e } => {
            let name = match op {
                ImmediateOp::Or => "OR",
                ImmediateOp::And => "AND",
                ImmediateOp::Sub => "SUB",
                ImmediateOp::Add => "ADD",
                ImmediateOp::Eor => "EOR",
                ImmediateOp::Cmp => "CMP",
            };
            format!("{name}.{} #, {}", size(s), ea(e))
        }
        Quick {
            add,
            size: s,
            data,
            ea: e,
        } => format!(
            "{}.{} {data}, {}",
            if add { "ADD" } else { "SUB" },
            size(s),
            ea(e)
        ),
        Address {
            op,
            size: s,
            ea: e,
            reg,
        } => {
            let name = match op {
                AddressOp::Add => "ADDA",
                AddressOp::Sub => "SUBA",
                AddressOp::Cmp => "CMPA",
            };
            format!("{name}.{} {}, A{reg}", size(s), ea(e))
        }
        Extend {
            op,
            size: s,
            memory,
            src,
            dst,
        } => {
            let name = match op {
                ExtendOp::Addx => format!("ADDX.{}", size(s)),
                ExtendOp::Subx => format!("SUBX.{}", size(s)),
                ExtendOp::Abcd => "ABCD".into(),
                ExtendOp::Sbcd => "SBCD".into(),
            };
            if memory {
                format!("{name} -(A{src}), -(A{dst})")
            } else {
                format!("{name} D{src}, D{dst}")
            }
        }
        Cmpm { size: s, src, dst } => format!("CMP.{} (A{src})+, (A{dst})+", size(s)),
        Unary { op, size: s, ea: e } => {
            let name = match op {
                UnaryOp::Negx => format!("NEGX.{}", size(s)),
                UnaryOp::Clr => format!("CLR.{}", size(s)),
                UnaryOp::Neg => format!("NEG.{}", size(s)),
                UnaryOp::Not => format!("NOT.{}", size(s)),
                UnaryOp::Tst => format!("TST.{}", size(s)),
                UnaryOp::Nbcd => "NBCD".into(),
                UnaryOp::Tas => "TAS".into(),
            };
            format!("{name} {}", ea(e))
        }
        ShiftRegister {
            op,
            left,
            size: s,
            count,
            reg,
        } => {
            let count = match count {
                ShiftCount::Immediate(n) => n.to_string(),
                ShiftCount::Register(r) => format!("D{r}"),
            };
            format!("{}.{} {count}, D{reg}", shift_name(op, left), size(s))
        }
        ShiftMemory { op, left, ea: e } => format!("{}.w {}", shift_name(op, left), ea(e)),
        Bit { op, bit, ea: e } => {
            let name = match op {
                BitOp::Test => "BTST",
                BitOp::Change => "BCHG",
                BitOp::Clear => "BCLR",
                BitOp::Set => "BSET",
            };
            let bit = match bit {
                BitNumber::Immediate => "#".into(),
                BitNumber::Register(r) => format!("D{r}"),
            };
            format!("{name} {bit}, {}", ea(e))
        }
        Move { size: s, src, dst } => format!("MOVE.{} {}, {}", size(s), ea(src), ea(dst)),
        Movea { size: s, src, reg } => format!("MOVEA.{} {}, A{reg}", size(s), ea(src)),
        Moveq { data, reg } => format!("MOVE.q {data}, D{reg}"),
        Movep {
            size: s,
            to_memory,
            data_reg,
            addr_reg,
        } => {
            if to_memory {
                format!("MOVEP.{} D{data_reg}, (d16, A{addr_reg})", size(s))
            } else {
                format!("MOVEP.{} (d16, A{addr_reg}), D{data_reg}", size(s))
            }
        }
        Movem {
            size: s,
            to_registers,
            ea: e,
        } => {
            if to_registers {
                format!("MOVEM.{} {}, #", size(s), ea(e))
            } else {
                format!("MOVEM.{} #, {}", size(s), ea(e))
            }
        }
        MoveFromSr { ea: e } => format!("MOVEfromSR {}", ea(e)),
        MoveToCcr { ea: e } => format!("MOVEtoCCR {}", ea(e)),
        MoveToSr { ea: e } => format!("MOVEtoSR {}", ea(e)),
        MoveUsp { to_usp, reg } => {
            format!("MOVE{}USP A{reg}", if to_usp { "to" } else { "from" })
        }
        ImmediateToCcr { op } | ImmediateToSr { op } => {
            let name = match op {
                StatusOp::Or => "ORI",
                StatusOp::And => "ANDI",
                StatusOp::Eor => "EORI",
            };
            let target = if matches!(instruction, ImmediateToCcr { .. }) {
                "CCR"
            } else {
                "SR"
            };
            format!("{name}to{target} #")
        }
        Branch {
            displacement: d, ..
        } => format!("Bcc {}", displacement(d)),
        Bsr { displacement: d } => format!("BSR {}", displacement(d)),
        DecrementBranch { reg, .. } => format!("DBcc D{reg}, #"),
        Set { ea: e, .. } => format!("Scc {}", ea(e)),
        Jmp { ea: e } => format!("JMP {}", ea(e)),
        Jsr { ea: e } => format!("JSR {}", ea(e)),
        Lea { ea: e, reg } => format!("LEA {}, A{reg}", ea(e)),
        Pea { ea: e } => format!("PEA {}", ea(e)),
        Chk { ea: e, reg } => format!("CHK {}, D{reg}", ea(e)),
        Multiply { signed, ea: e, reg } => {
            format!("MUL{} {}, D{reg}", if signed { "S" } else { "U" }, ea(e))
        }
        Divide { signed, ea: e, reg } => {
            format!("DIV{} {}, D{reg}", if signed { "S" } else { "U" }, ea(e))
        }
        Exchange { mode, rx, ry } => match mode {
            ExchangeMode::DataData => format!("EXG D{rx}, D{ry}"),
            ExchangeMode::AddrAddr => format!("EXG A{rx}, A{ry}"),
            ExchangeMode::DataAddr => format!("EXG D{rx}, A{ry}"),
        },
        Ext { size: s, reg } => format!("EXT.{} D{reg}", size(s)),
        Swap { reg } => format!("SWAP D{reg}"),
        Link { reg } => format!("LINK A{reg}, #"),
        Unlk { reg } => format!("UNLINK A{reg}"),
        Trap { vector } => format!("TRAP {vector}"),
        Trapv => "TRAPV".into(),
        Rte => "RTE".into(),
        Rtr => "RTR".into(),
        Rts => "RTS".into(),
        Nop => "NOP".into(),
        Reset => "RESET".into(),
        Stop => "STOP #".into(),
        Illegal | LineA | LineF => "None".into(),
    }
}

#[test]
#[ignore = "needs test-data/68000.official.json (scripts/fetch-test-data.sh)"]
fn matches_the_reference_map() {
    let path = env::var("DECODE_MAP").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/test-data/68000.official.json").into()
    });
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{path}: {err} (run scripts/fetch-test-data.sh)"));
    let map: Value = serde_json::from_str(&text).unwrap();

    let mut mismatches = Vec::new();
    let mut valid = 0;
    for opcode in 0..=u16::MAX {
        let expected = map[format!("{opcode:04x}")].as_str().unwrap();
        let got = reference(decode(opcode));
        if expected != "None" {
            valid += 1;
        }
        if got != expected {
            mismatches.push(format!("{opcode:04x}: got {got:?}, want {expected:?}"));
        }
    }
    for line in mismatches.iter().take(40) {
        eprintln!("{line}");
    }
    assert!(
        mismatches.is_empty(),
        "{} of 65536 opcodes differ ({valid} valid in the map)",
        mismatches.len()
    );
}
