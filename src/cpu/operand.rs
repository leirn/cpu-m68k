//! Effective addresses: computing them (with their extension words,
//! prefetches and internal cycles), then reading and writing operands.

use super::{Cpu, Result};
use crate::Bus;
use crate::instruction::{Ea, Size};

/// A resolved effective address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    DataReg(u8),
    AddrReg(u8),
    Memory(u32),
    Immediate(u32),
}

/// Mask of the bits of a size.
pub(crate) fn mask(size: Size) -> u32 {
    match size {
        Size::Byte => 0xff,
        Size::Word => 0xffff,
        Size::Long => 0xffff_ffff,
    }
}

/// Most significant bit of a size.
pub(crate) fn msb(size: Size) -> u32 {
    match size {
        Size::Byte => 0x80,
        Size::Word => 0x8000,
        Size::Long => 0x8000_0000,
    }
}

/// Sign extension of the low `size` bits.
pub(crate) fn sign_extend(value: u32, size: Size) -> u32 {
    match size {
        Size::Byte => value as u8 as i8 as i32 as u32,
        Size::Word => value as u16 as i16 as i32 as u32,
        Size::Long => value,
    }
}

impl Cpu {
    /// Computes an effective address. Extension words are taken from the
    /// prefetch queue, each followed by a prefetch; `-(An)` and the indexed
    /// modes spend 2 internal clocks first. (An)+ and -(An) update An here.
    pub(crate) fn resolve(&mut self, bus: &mut impl Bus, ea: Ea, size: Size) -> Result<Operand> {
        Ok(match ea {
            Ea::DataReg(r) => Operand::DataReg(r),
            Ea::AddrReg(r) => Operand::AddrReg(r),
            Ea::Indirect(r) => Operand::Memory(self.regs.addr(r.into())),
            Ea::PostInc(r) => {
                let address = self.regs.addr(r.into());
                self.regs
                    .set_addr(r.into(), address.wrapping_add(Self::step_size(size, r)));
                Operand::Memory(address)
            }
            Ea::PreDec(r) => {
                self.idle(bus, 2);
                let address = self
                    .regs
                    .addr(r.into())
                    .wrapping_sub(Self::step_size(size, r));
                self.regs.set_addr(r.into(), address);
                Operand::Memory(address)
            }
            Ea::Disp(r) => {
                let displacement = self.extension_np(bus)? as i16 as u32;
                Operand::Memory(self.regs.addr(r.into()).wrapping_add(displacement))
            }
            Ea::Index(r) => {
                self.idle(bus, 2);
                let base = self.regs.addr(r.into());
                let extension = self.extension_np(bus)?;
                Operand::Memory(self.indexed(base, extension))
            }
            Ea::AbsShort => Operand::Memory(self.extension_np(bus)? as i16 as u32),
            Ea::AbsLong => {
                let high = self.extension_np(bus)?;
                let low = self.extension_np(bus)?;
                Operand::Memory((u32::from(high) << 16) | u32::from(low))
            }
            Ea::PcDisp => {
                // Relative to the extension word, which is at PC + 2
                let base = self.regs.pc.wrapping_add(2);
                let displacement = self.extension_np(bus)? as i16 as u32;
                Operand::Memory(base.wrapping_add(displacement))
            }
            Ea::PcIndex => {
                self.idle(bus, 2);
                let base = self.regs.pc.wrapping_add(2);
                let extension = self.extension_np(bus)?;
                Operand::Memory(self.indexed(base, extension))
            }
            Ea::Immediate => Operand::Immediate(self.immediate(bus, size)?),
        })
    }

    /// Immediate data: one extension word, two for a long.
    pub(crate) fn immediate(&mut self, bus: &mut impl Bus, size: Size) -> Result<u32> {
        Ok(match size {
            Size::Byte => u32::from(self.extension_np(bus)? & 0xff),
            Size::Word => u32::from(self.extension_np(bus)?),
            Size::Long => {
                let high = self.extension_np(bus)?;
                let low = self.extension_np(bus)?;
                (u32::from(high) << 16) | u32::from(low)
            }
        })
    }

    /// `d8(base,Xn)`: brief extension word D/A, register, W/L, displacement.
    pub(crate) fn indexed(&self, base: u32, extension: u16) -> u32 {
        let reg = usize::from((extension >> 12) & 7);
        let index = if extension & 0x8000 != 0 {
            self.regs.addr(reg)
        } else {
            self.regs.d[reg]
        };
        let index = if extension & 0x0800 != 0 {
            index
        } else {
            index as u16 as i16 as u32
        };
        base.wrapping_add(index)
            .wrapping_add(extension as u8 as i8 as u32)
    }

    /// Reads an operand of `size`, zero-extended.
    pub(crate) fn read_operand(
        &mut self,
        bus: &mut impl Bus,
        operand: Operand,
        size: Size,
    ) -> Result<u32> {
        Ok(match operand {
            Operand::DataReg(r) => self.regs.d[usize::from(r)] & mask(size),
            Operand::AddrReg(r) => self.regs.addr(r.into()) & mask(size),
            Operand::Memory(address) => self.read_sized(bus, address, size)?,
            Operand::Immediate(value) => value & mask(size),
        })
    }

    /// Writes an operand of `size`: only the low bits of a data register
    /// change, an address register takes the whole (sign-extended) value.
    pub(crate) fn write_operand(
        &mut self,
        bus: &mut impl Bus,
        operand: Operand,
        size: Size,
        value: u32,
        high_first: bool,
    ) -> Result<()> {
        match operand {
            Operand::DataReg(r) => {
                let d = &mut self.regs.d[usize::from(r)];
                *d = (*d & !mask(size)) | (value & mask(size));
            }
            Operand::AddrReg(r) => self.regs.set_addr(r.into(), sign_extend(value, size)),
            Operand::Memory(address) => self.write_sized(bus, address, size, value, high_first)?,
            Operand::Immediate(_) => unreachable!("immediate destination"),
        }
        Ok(())
    }

    /// Resolves and reads.
    pub(crate) fn read_ea(
        &mut self,
        bus: &mut impl Bus,
        ea: Ea,
        size: Size,
    ) -> Result<(Operand, u32)> {
        let operand = self.resolve(bus, ea, size)?;
        let value = self.read_operand(bus, operand, size)?;
        Ok((operand, value))
    }
}
