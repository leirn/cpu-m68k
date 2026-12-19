//! Bus cycles: 4 clocks each, word accesses fault on odd addresses.
//!
//! The prefetch queue follows the real CPU: `prefetch[0]` is IR (the
//! opcode), `prefetch[1]` IRC (the next word). An extension word is taken
//! from IRC ([`Cpu::extension`]), which a later prefetch cycle ([`Cpu::np`])
//! refills from PC + 4 while PC moves on by 2. An instruction ends with
//! [`Cpu::prefetch_next`]: IR takes the next opcode from IRC, and IRC is
//! refilled.

use super::{AddressError, Cpu, Result};
use crate::Bus;
use crate::instruction::Size;

const ADDRESS_MASK: u32 = 0x00ff_ffff;

impl Cpu {
    pub(crate) fn idle(&mut self, bus: &mut impl Bus, cycles: u32) {
        self.cycles += u64::from(cycles);
        bus.tick(cycles);
    }

    fn check_alignment(address: u32, write: bool, program: bool) -> Result<()> {
        if address & 1 != 0 {
            Err(AddressError {
                address,
                write,
                program,
            })
        } else {
            Ok(())
        }
    }

    pub(crate) fn read_byte(&mut self, bus: &mut impl Bus, address: u32) -> Result<u8> {
        self.idle(bus, 4);
        Ok(bus.read_byte(address & ADDRESS_MASK))
    }

    pub(crate) fn read_word(&mut self, bus: &mut impl Bus, address: u32) -> Result<u16> {
        Self::check_alignment(address, false, false)?;
        self.idle(bus, 4);
        Ok(bus.read_word(address & ADDRESS_MASK))
    }

    /// High word, then low word.
    pub(crate) fn read_long(&mut self, bus: &mut impl Bus, address: u32) -> Result<u32> {
        let high = self.read_word(bus, address)?;
        let low = self.read_word(bus, address.wrapping_add(2))?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }

    pub(crate) fn read_sized(
        &mut self,
        bus: &mut impl Bus,
        address: u32,
        size: Size,
    ) -> Result<u32> {
        Ok(match size {
            Size::Byte => u32::from(self.read_byte(bus, address)?),
            Size::Word => u32::from(self.read_word(bus, address)?),
            Size::Long => self.read_long(bus, address)?,
        })
    }

    pub(crate) fn write_byte(&mut self, bus: &mut impl Bus, address: u32, value: u8) -> Result<()> {
        self.idle(bus, 4);
        bus.write_byte(address & ADDRESS_MASK, value);
        Ok(())
    }

    pub(crate) fn write_word(
        &mut self,
        bus: &mut impl Bus,
        address: u32,
        value: u16,
    ) -> Result<()> {
        Self::check_alignment(address, true, false)?;
        self.idle(bus, 4);
        bus.write_word(address & ADDRESS_MASK, value);
        Ok(())
    }

    /// Long write in two word cycles: low word first (read-modify-write
    /// instructions, `-(An)`), or high word first (MOVE to other modes).
    pub(crate) fn write_long(
        &mut self,
        bus: &mut impl Bus,
        address: u32,
        value: u32,
        high_first: bool,
    ) -> Result<()> {
        // The fault is reported on the first word written
        if high_first {
            self.write_word(bus, address, (value >> 16) as u16)?;
            self.write_word(bus, address.wrapping_add(2), value as u16)
        } else {
            Self::check_alignment(address, true, false)?;
            self.write_word(bus, address.wrapping_add(2), value as u16)?;
            self.write_word(bus, address, (value >> 16) as u16)
        }
    }

    pub(crate) fn write_sized(
        &mut self,
        bus: &mut impl Bus,
        address: u32,
        size: Size,
        value: u32,
        high_first: bool,
    ) -> Result<()> {
        match size {
            Size::Byte => self.write_byte(bus, address, value as u8),
            Size::Word => self.write_word(bus, address, value as u16),
            Size::Long => self.write_long(bus, address, value, high_first),
        }
    }

    /// Program fetch: fails on an odd address, like data accesses.
    pub(crate) fn read_program(&mut self, bus: &mut impl Bus, address: u32) -> Result<u16> {
        Self::check_alignment(address, false, true)?;
        self.idle(bus, 4);
        Ok(bus.read_word(address & ADDRESS_MASK))
    }

    /// The word in IRC, as an extension word. It is replaced by the next
    /// [`Cpu::np`].
    pub(crate) fn extension(&self) -> u16 {
        self.prefetch[1]
    }

    /// Prefetch cycle: IRC is refilled from PC + 4, PC moves on by 2.
    pub(crate) fn np(&mut self, bus: &mut impl Bus) -> Result<()> {
        self.prefetch[1] = self.read_program(bus, self.regs.pc.wrapping_add(4))?;
        self.regs.pc = self.regs.pc.wrapping_add(2);
        Ok(())
    }

    /// Takes the extension word in IRC, then refills IRC.
    pub(crate) fn extension_np(&mut self, bus: &mut impl Bus) -> Result<u16> {
        let word = self.extension();
        self.np(bus)?;
        Ok(word)
    }

    /// End of an instruction: the next opcode moves from IRC to IR, and IRC
    /// is refilled.
    pub(crate) fn prefetch_next(&mut self, bus: &mut impl Bus) -> Result<()> {
        self.prefetch[0] = self.prefetch[1];
        self.np(bus)
    }

    /// Loads the prefetch queue at `target`: two prefetches with 2 internal
    /// clocks between them. PC ends on `target`.
    pub(crate) fn jump(&mut self, bus: &mut impl Bus, target: u32) -> Result<()> {
        // On an odd target the address error frame holds target - 4, as
        // if PC had already been set up for the prefetch
        self.regs.pc = if target & 1 != 0 {
            target.wrapping_sub(4)
        } else {
            target
        };
        self.prefetch[0] = self.read_program(bus, target)?;
        self.prefetch[1] = self.read_program(bus, target.wrapping_add(2))?;
        Ok(())
    }

    /// A7 decrement or increment for a byte: A7 stays even.
    pub(crate) fn step_size(size: Size, reg: u8) -> u32 {
        match size {
            Size::Byte if reg == 7 => 2,
            Size::Byte => 1,
            Size::Word => 2,
            Size::Long => 4,
        }
    }
}
