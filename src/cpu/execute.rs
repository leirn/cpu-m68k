//! Instruction execution, dispatched on the decoded [`Instruction`].

use super::operand::{Operand, mask, msb, sign_extend};
use super::{Cpu, Result, sr};
use crate::Bus;
use crate::instruction::*;

impl Cpu {
    pub(crate) fn execute(&mut self, bus: &mut impl Bus, instruction: Instruction) -> Result<()> {
        use Instruction::*;
        match instruction {
            Nop => self.prefetch_next(bus),
            Move { size, src, dst } => self.op_move(bus, size, src, dst),
            Movea { size, src, reg } => {
                let (_, value) = self.read_ea(bus, src, size)?;
                self.regs.set_addr(reg.into(), sign_extend(value, size));
                self.prefetch_next(bus)
            }
            Moveq { data, reg } => {
                let value = data as i32 as u32;
                self.regs.d[usize::from(reg)] = value;
                self.set_nz(value, Size::Long);
                self.clear_vc();
                self.prefetch_next(bus)
            }
            instruction => unimplemented!("68000 {instruction:?} (opcode {:#06x})", self.ir),
        }
    }

    // ---------------------------------------------------------------- Flags

    pub(crate) fn set_flag(&mut self, flag: u16, set: bool) {
        if set {
            self.regs.sr |= flag;
        } else {
            self.regs.sr &= !flag;
        }
    }

    /// N and Z from a result of `size`.
    pub(crate) fn set_nz(&mut self, value: u32, size: Size) {
        self.set_flag(sr::N, value & msb(size) != 0);
        self.set_flag(sr::Z, value & mask(size) == 0);
    }

    pub(crate) fn clear_vc(&mut self) {
        self.regs.sr &= !(sr::V | sr::C);
    }

    // ---------------------------------------------------------------- MOVE

    /// MOVE: flags are set as soon as the source is read, before the
    /// destination is written. `-(An)` takes the next prefetch before the
    /// write, `(xxx).l` writes as soon as the low word of the address is in
    /// the prefetch queue.
    fn op_move(&mut self, bus: &mut impl Bus, size: Size, src: Ea, dst: Ea) -> Result<()> {
        let (_, value) = self.read_ea(bus, src, size)?;
        self.set_nz(value, size);
        self.clear_vc();
        match dst {
            Ea::DataReg(r) => {
                self.write_operand(bus, Operand::DataReg(r), size, value, true)?;
                self.prefetch_next(bus)
            }
            Ea::PostInc(r) => {
                // An moves on only once the write is done
                let address = self.regs.addr(r.into());
                self.write_sized(bus, address, size, value, true)?;
                self.regs
                    .set_addr(r.into(), address.wrapping_add(Self::step_size(size, r)));
                self.prefetch_next(bus)
            }
            Ea::PreDec(r) => {
                self.prefetch_next(bus)?;
                if size == Size::Long {
                    // Low word, then high word, An decremented before each
                    let address = self.regs.addr(r.into()).wrapping_sub(2);
                    self.regs.set_addr(r.into(), address);
                    self.write_word(bus, address, value as u16)?;
                    let address = address.wrapping_sub(2);
                    self.regs.set_addr(r.into(), address);
                    self.write_word(bus, address, (value >> 16) as u16)
                } else {
                    let address = self
                        .regs
                        .addr(r.into())
                        .wrapping_sub(Self::step_size(size, r));
                    self.regs.set_addr(r.into(), address);
                    self.write_sized(bus, address, size, value, false)
                }
            }
            // From memory, the write starts as soon as the address is
            // complete; from a register or an immediate it waits for the
            // usual prefetch
            Ea::AbsLong if src.is_memory() => {
                let high = self.extension_np(bus)?;
                let low = self.extension();
                let address = (u32::from(high) << 16) | u32::from(low);
                self.write_sized(bus, address, size, value, true)?;
                self.np(bus)?;
                self.prefetch_next(bus)
            }
            _ => {
                let operand = self.resolve(bus, dst, size)?;
                self.write_operand(bus, operand, size, value, true)?;
                self.prefetch_next(bus)
            }
        }
    }
}
