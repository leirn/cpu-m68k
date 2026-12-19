//! Decoded 68000 instructions.
//!
//! [`crate::decode`] turns a 16-bit opcode into an [`Instruction`]. The
//! extension words (immediates, displacements, absolute addresses, MOVEM
//! masks) are not part of it: they are read while executing.

/// Operand size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Byte,
    Word,
    Long,
}

impl Size {
    /// Operand size in bytes.
    pub fn bytes(self) -> u32 {
        match self {
            Size::Byte => 1,
            Size::Word => 2,
            Size::Long => 4,
        }
    }
}

/// Effective address: the 12 addressing modes of the 68000.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ea {
    /// `Dn`
    DataReg(u8),
    /// `An`
    AddrReg(u8),
    /// `(An)`
    Indirect(u8),
    /// `(An)+`
    PostInc(u8),
    /// `-(An)`
    PreDec(u8),
    /// `(d16,An)`
    Disp(u8),
    /// `(d8,An,Xn)`
    Index(u8),
    /// `(xxx).w`
    AbsShort,
    /// `(xxx).l`
    AbsLong,
    /// `(d16,PC)`
    PcDisp,
    /// `(d8,PC,Xn)`
    PcIndex,
    /// `#imm`
    Immediate,
}

impl Ea {
    /// The 6-bit field of an opcode: 3 bits of mode, 3 bits of register.
    /// Mode 7 uses the register field to pick the modes without register.
    pub fn from_fields(mode: u16, reg: u16) -> Option<Ea> {
        let reg = reg as u8;
        Some(match mode {
            0 => Ea::DataReg(reg),
            1 => Ea::AddrReg(reg),
            2 => Ea::Indirect(reg),
            3 => Ea::PostInc(reg),
            4 => Ea::PreDec(reg),
            5 => Ea::Disp(reg),
            6 => Ea::Index(reg),
            _ => match reg {
                0 => Ea::AbsShort,
                1 => Ea::AbsLong,
                2 => Ea::PcDisp,
                3 => Ea::PcIndex,
                4 => Ea::Immediate,
                _ => return None,
            },
        })
    }

    /// Whether the operand is in memory (not a register or an immediate).
    pub fn is_memory(self) -> bool {
        !matches!(self, Ea::DataReg(_) | Ea::AddrReg(_) | Ea::Immediate)
    }

    /// One bit per mode, for the classes of [`ea_class`].
    pub fn class_bit(self) -> u16 {
        1 << match self {
            Ea::DataReg(_) => 0,
            Ea::AddrReg(_) => 1,
            Ea::Indirect(_) => 2,
            Ea::PostInc(_) => 3,
            Ea::PreDec(_) => 4,
            Ea::Disp(_) => 5,
            Ea::Index(_) => 6,
            Ea::AbsShort => 7,
            Ea::AbsLong => 8,
            Ea::PcDisp => 9,
            Ea::PcIndex => 10,
            Ea::Immediate => 11,
        }
    }
}

/// Classes of addressing modes, as named in the Motorola manual. Each
/// instruction accepts one of them (or a union).
pub mod ea_class {
    const DATA_REG: u16 = 1 << 0;
    const ADDR_REG: u16 = 1 << 1;
    const INDIRECT: u16 = 1 << 2;
    const POST_INC: u16 = 1 << 3;
    const PRE_DEC: u16 = 1 << 4;
    const DISP: u16 = 1 << 5;
    const INDEX: u16 = 1 << 6;
    const ABS_SHORT: u16 = 1 << 7;
    const ABS_LONG: u16 = 1 << 8;
    const PC_DISP: u16 = 1 << 9;
    const PC_INDEX: u16 = 1 << 10;

    pub const ALL: u16 = 0x0fff;
    /// All but An
    pub const DATA: u16 = ALL & !ADDR_REG;
    /// All but Dn and An
    pub const MEMORY: u16 = DATA & !DATA_REG;
    /// What can be written: no PC-relative, no immediate
    pub const ALTERABLE: u16 =
        DATA_REG | ADDR_REG | INDIRECT | POST_INC | PRE_DEC | DISP | INDEX | ABS_SHORT | ABS_LONG;
    pub const DATA_ALTERABLE: u16 = DATA & ALTERABLE;
    pub const MEMORY_ALTERABLE: u16 = MEMORY & ALTERABLE;
    /// Memory without size-dependent side effects: no (An)+, -(An), #
    pub const CONTROL: u16 = INDIRECT | DISP | INDEX | ABS_SHORT | ABS_LONG | PC_DISP | PC_INDEX;
    pub const CONTROL_ALTERABLE: u16 = CONTROL & ALTERABLE;
    /// MOVEM registers to memory
    pub const MOVEM_TO_MEMORY: u16 = CONTROL_ALTERABLE | PRE_DEC;
    /// MOVEM memory to registers
    pub const MOVEM_TO_REGISTERS: u16 = CONTROL | POST_INC;
}

/// ADD, SUB, AND, OR, EOR, CMP with a data register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    And,
    Or,
    Eor,
    Cmp,
}

/// ORI, ANDI, SUBI, ADDI, EORI, CMPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImmediateOp {
    Or,
    And,
    Sub,
    Add,
    Eor,
    Cmp,
}

/// ADDA, SUBA, CMPA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressOp {
    Add,
    Sub,
    Cmp,
}

/// ADDX, SUBX, ABCD, SBCD: register to register, or -(Ay) to -(Ax).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtendOp {
    Addx,
    Subx,
    Abcd,
    Sbcd,
}

/// NEGX, CLR, NEG, NOT, TST, NBCD, TAS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Negx,
    Clr,
    Neg,
    Not,
    Tst,
    Nbcd,
    Tas,
}

/// ASx, LSx, ROXx, ROx.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftOp {
    Arithmetic,
    Logical,
    RotateExtend,
    Rotate,
}

/// Shift count of the register forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftCount {
    /// 1 to 8
    Immediate(u8),
    /// Dn modulo 64
    Register(u8),
}

/// BTST, BCHG, BCLR, BSET.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitOp {
    Test,
    Change,
    Clear,
    Set,
}

/// Bit number of the bit instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitNumber {
    /// In the extension word
    Immediate,
    /// In Dn
    Register(u8),
}

/// ORI, ANDI, EORI to CCR or SR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusOp {
    Or,
    And,
    Eor,
}

/// EXG register pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeMode {
    DataData,
    AddrAddr,
    DataAddr,
}

/// A decoded 68000 instruction. `reg` fields are register numbers 0-7,
/// `cond` fields condition codes 0-15 (T, F, HI, LS, CC, CS, NE, EQ, VC, VS,
/// PL, MI, GE, LT, GT, LE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    /// `op <ea>,Dn` or `op Dn,<ea>` (EOR only has the second form)
    Binary {
        op: BinaryOp,
        size: Size,
        ea: Ea,
        reg: u8,
        to_ea: bool,
    },
    /// `opI #imm,<ea>`
    Immediate {
        op: ImmediateOp,
        size: Size,
        ea: Ea,
    },
    /// `ADDQ #data,<ea>` / `SUBQ #data,<ea>`, data 1 to 8
    Quick {
        add: bool,
        size: Size,
        data: u8,
        ea: Ea,
    },
    /// `ADDA <ea>,An`, `SUBA <ea>,An`, `CMPA <ea>,An` (word or long)
    Address {
        op: AddressOp,
        size: Size,
        ea: Ea,
        reg: u8,
    },
    /// `ADDX Dy,Dx` / `ADDX -(Ay),-(Ax)`, and SUBX, ABCD, SBCD (byte)
    Extend {
        op: ExtendOp,
        size: Size,
        memory: bool,
        src: u8,
        dst: u8,
    },
    /// `CMPM (Ay)+,(Ax)+`
    Cmpm {
        size: Size,
        src: u8,
        dst: u8,
    },
    /// `NEGX`, `CLR`, `NEG`, `NOT`, `TST` on `<ea>`; NBCD and TAS are byte
    Unary {
        op: UnaryOp,
        size: Size,
        ea: Ea,
    },
    /// Shift or rotate of Dn
    ShiftRegister {
        op: ShiftOp,
        left: bool,
        size: Size,
        count: ShiftCount,
        reg: u8,
    },
    /// Shift or rotate of a memory word by 1
    ShiftMemory {
        op: ShiftOp,
        left: bool,
        ea: Ea,
    },
    /// `BTST`, `BCHG`, `BCLR`, `BSET`: long on Dn, byte in memory
    Bit {
        op: BitOp,
        bit: BitNumber,
        ea: Ea,
    },
    /// `MOVE <ea>,<ea>`
    Move {
        size: Size,
        src: Ea,
        dst: Ea,
    },
    /// `MOVEA <ea>,An`
    Movea {
        size: Size,
        src: Ea,
        reg: u8,
    },
    /// `MOVEQ #data,Dn`
    Moveq {
        data: i8,
        reg: u8,
    },
    /// `MOVEP d16(Ay),Dx` / `MOVEP Dx,d16(Ay)`
    Movep {
        size: Size,
        to_memory: bool,
        data_reg: u8,
        addr_reg: u8,
    },
    /// `MOVEM <list>,<ea>` / `MOVEM <ea>,<list>`, list in the extension word
    Movem {
        size: Size,
        to_registers: bool,
        ea: Ea,
    },
    /// `MOVE SR,<ea>`
    MoveFromSr {
        ea: Ea,
    },
    /// `MOVE <ea>,CCR`
    MoveToCcr {
        ea: Ea,
    },
    /// `MOVE <ea>,SR`
    MoveToSr {
        ea: Ea,
    },
    /// `MOVE An,USP` / `MOVE USP,An`
    MoveUsp {
        to_usp: bool,
        reg: u8,
    },
    /// `ORI/ANDI/EORI #imm,CCR`
    ImmediateToCcr {
        op: StatusOp,
    },
    /// `ORI/ANDI/EORI #imm,SR`
    ImmediateToSr {
        op: StatusOp,
    },
    /// `Bcc`, BRA for `cond` 0; 8-bit displacement, 0 for a 16-bit one
    Branch {
        cond: u8,
        displacement: i8,
    },
    /// `BSR`; 8-bit displacement, 0 for a 16-bit one
    Bsr {
        displacement: i8,
    },
    /// `DBcc Dn,<label>`
    DecrementBranch {
        cond: u8,
        reg: u8,
    },
    /// `Scc <ea>`
    Set {
        cond: u8,
        ea: Ea,
    },
    Jmp {
        ea: Ea,
    },
    Jsr {
        ea: Ea,
    },
    Lea {
        ea: Ea,
        reg: u8,
    },
    Pea {
        ea: Ea,
    },
    /// `CHK <ea>,Dn` (word)
    Chk {
        ea: Ea,
        reg: u8,
    },
    /// `MULU`/`MULS <ea>,Dn` (16 x 16 -> 32)
    Multiply {
        signed: bool,
        ea: Ea,
        reg: u8,
    },
    /// `DIVU`/`DIVS <ea>,Dn` (32 / 16)
    Divide {
        signed: bool,
        ea: Ea,
        reg: u8,
    },
    /// `EXG Rx,Ry`
    Exchange {
        mode: ExchangeMode,
        rx: u8,
        ry: u8,
    },
    /// `EXT.w Dn` (byte to word) / `EXT.l Dn` (word to long)
    Ext {
        size: Size,
        reg: u8,
    },
    Swap {
        reg: u8,
    },
    /// `LINK An,#d16`
    Link {
        reg: u8,
    },
    Unlk {
        reg: u8,
    },
    Trap {
        vector: u8,
    },
    Trapv,
    Rte,
    Rtr,
    Rts,
    Nop,
    Reset,
    /// `STOP #imm`
    Stop,
    /// Undefined opcode, ILLEGAL (0x4AFC) included: exception 4
    Illegal,
    /// 1010 line: exception 10
    LineA,
    /// 1111 line: exception 11
    LineF,
}
