//! Instruction execution, dispatched on the decoded [`Instruction`].
//!
//! Each instruction performs its bus cycles in the order of the real CPU,
//! and ends with the prefetch of the next opcode (`prefetch_next`), except
//! for the jumps, which refill the queue at their target.

use super::operand::{Operand, mask, msb, sign_extend};
use super::{Cpu, Result, sr, vector};
use crate::Bus;
use crate::instruction::*;

impl Cpu {
    pub(crate) fn execute(&mut self, bus: &mut impl Bus, instruction: Instruction) -> Result<()> {
        use Instruction::*;
        match instruction {
            Binary {
                op,
                size,
                ea,
                reg,
                to_ea,
            } => self.op_binary(bus, op, size, ea, reg, to_ea),
            Immediate { op, size, ea } => self.op_immediate(bus, op, size, ea),
            Quick {
                add,
                size,
                data,
                ea,
            } => self.op_quick(bus, add, size, data, ea),
            Address { op, size, ea, reg } => self.op_address(bus, op, size, ea, reg),
            Extend {
                op,
                size,
                memory,
                src,
                dst,
            } => self.op_extend(bus, op, size, memory, src, dst),
            Cmpm { size, src, dst } => {
                let source = self.read_ea(bus, Ea::PostInc(src), size)?.1;
                let destination = self.read_ea(bus, Ea::PostInc(dst), size)?.1;
                self.sub(size, destination, source, false, Flags::Compare);
                self.prefetch_next(bus)
            }
            Unary { op, size, ea } => self.op_unary(bus, op, size, ea),
            ShiftRegister {
                op,
                left,
                size,
                count,
                reg,
            } => {
                let count = match count {
                    ShiftCount::Immediate(n) => u32::from(n),
                    ShiftCount::Register(r) => self.regs.d[usize::from(r)] & 63,
                };
                let value = self.regs.d[usize::from(reg)] & mask(size);
                let result = self.shift(op, left, size, value, count);
                let d = &mut self.regs.d[usize::from(reg)];
                *d = (*d & !mask(size)) | result;
                self.prefetch_next(bus)?;
                let extra = if size == Size::Long { 4 } else { 2 };
                self.idle(bus, extra + 2 * count);
                Ok(())
            }
            ShiftMemory { op, left, ea } => {
                let (operand, value) = self.read_ea(bus, ea, Size::Word)?;
                let result = self.shift(op, left, Size::Word, value, 1);
                self.prefetch_next(bus)?;
                self.write_operand(bus, operand, Size::Word, result, true)
            }
            Bit { op, bit, ea } => self.op_bit(bus, op, bit, ea),
            Move { size, src, dst } => self.op_move(bus, size, src, dst),
            Movea { size, src, reg } => {
                let (_, value) = self.read_ea(bus, src, size)?;
                self.regs.set_addr(reg.into(), sign_extend(value, size));
                self.prefetch_next(bus)
            }
            Moveq { data, reg } => {
                let value = data as i32 as u32;
                self.regs.d[usize::from(reg)] = value;
                self.set_logic_flags(value, Size::Long);
                self.prefetch_next(bus)
            }
            Movep {
                size,
                to_memory,
                data_reg,
                addr_reg,
            } => self.op_movep(bus, size, to_memory, data_reg, addr_reg),
            Movem {
                size,
                to_registers,
                ea,
            } => {
                if to_registers {
                    self.op_movem_load(bus, size, ea)
                } else {
                    self.op_movem_store(bus, size, ea)
                }
            }
            MoveFromSr { ea } => {
                let sr = u32::from(self.regs.sr);
                if let Ea::DataReg(r) = ea {
                    self.write_operand(bus, Operand::DataReg(r), Size::Word, sr, true)?;
                    self.prefetch_next(bus)?;
                    self.idle(bus, 2);
                    Ok(())
                } else {
                    // The 68000 reads the destination before writing it
                    let (operand, _) = self.read_ea(bus, ea, Size::Word)?;
                    self.prefetch_next(bus)?;
                    self.write_operand(bus, operand, Size::Word, sr, true)
                }
            }
            MoveToCcr { ea } => {
                let (_, value) = self.read_ea(bus, ea, Size::Word)?;
                self.idle(bus, 4);
                self.set_ccr(value as u16);
                self.refill(bus)
            }
            MoveToSr { ea } => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                let (_, value) = self.read_ea(bus, ea, Size::Word)?;
                self.idle(bus, 4);
                self.regs.set_sr(value as u16);
                self.refill(bus)
            }
            MoveUsp { to_usp, reg } => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                if to_usp {
                    self.regs.usp = self.regs.addr(reg.into());
                } else {
                    self.regs.set_addr(reg.into(), self.regs.usp);
                }
                self.prefetch_next(bus)
            }
            ImmediateToCcr { op } => {
                let value = self.extension_np(bus)? & sr::CCR;
                let ccr = self.regs.sr & sr::CCR;
                self.idle(bus, 8);
                self.set_ccr(Self::status_op(op, ccr, value));
                self.refill(bus)
            }
            ImmediateToSr { op } => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                let value = self.extension_np(bus)?;
                self.idle(bus, 8);
                self.regs.set_sr(Self::status_op(op, self.regs.sr, value));
                self.refill(bus)
            }
            Branch { cond, displacement } => self.op_branch(bus, cond, displacement),
            Bsr { displacement } => {
                let base = self.regs.pc.wrapping_add(2);
                let (target, return_pc) = if displacement == 0 {
                    let offset = self.extension() as i16 as u32;
                    (base.wrapping_add(offset), base.wrapping_add(2))
                } else {
                    (base.wrapping_add(displacement as i32 as u32), base)
                };
                self.idle(bus, 2);
                self.push_long(bus, return_pc)?;
                self.jump(bus, target)
            }
            DecrementBranch { cond, reg } => self.op_dbcc(bus, cond, reg),
            Set { cond, ea } => {
                let value = if self.condition(cond) { 0xff } else { 0 };
                if let Ea::DataReg(r) = ea {
                    self.write_operand(bus, Operand::DataReg(r), Size::Byte, value, true)?;
                    self.prefetch_next(bus)?;
                    if value != 0 {
                        self.idle(bus, 2);
                    }
                    Ok(())
                } else {
                    let (operand, _) = self.read_ea(bus, ea, Size::Byte)?;
                    self.prefetch_next(bus)?;
                    self.write_operand(bus, operand, Size::Byte, value, true)
                }
            }
            Jmp { ea } => {
                let (target, _) = self.control_address(bus, ea)?;
                self.jump(bus, target)
            }
            Jsr { ea } => {
                let (target, extension) = self.control_address(bus, ea)?;
                let return_pc = self.regs.pc.wrapping_add(if extension { 4 } else { 2 });
                if target & 1 != 0 {
                    // Same frame as a faulting jump
                    self.regs.pc = target.wrapping_sub(4);
                }
                let first = self.read_program(bus, target)?;
                self.push_long(bus, return_pc)?;
                self.regs.pc = target;
                self.prefetch[0] = first;
                self.prefetch[1] = self.read_program(bus, target.wrapping_add(2))?;
                Ok(())
            }
            Lea { ea, reg } => {
                let address = self.effective_address(bus, ea)?;
                self.regs.set_addr(reg.into(), address);
                self.prefetch_next(bus)
            }
            Pea { ea } => {
                let address = self.effective_address(bus, ea)?;
                if matches!(ea, Ea::AbsShort | Ea::AbsLong) {
                    self.push_long(bus, address)?;
                    self.prefetch_next(bus)
                } else {
                    self.prefetch_next(bus)?;
                    self.push_long(bus, address)
                }
            }
            Chk { ea, reg } => self.op_chk(bus, ea, reg),
            Multiply { signed, ea, reg } => self.op_multiply(bus, signed, ea, reg),
            Divide { signed, ea, reg } => self.op_divide(bus, signed, ea, reg),
            Exchange { mode, rx, ry } => {
                let (x, y) = (usize::from(rx), usize::from(ry));
                match mode {
                    ExchangeMode::DataData => self.regs.d.swap(x, y),
                    ExchangeMode::AddrAddr => {
                        let a = self.regs.addr(x);
                        self.regs.set_addr(x, self.regs.addr(y));
                        self.regs.set_addr(y, a);
                    }
                    ExchangeMode::DataAddr => {
                        let d = self.regs.d[x];
                        self.regs.d[x] = self.regs.addr(y);
                        self.regs.set_addr(y, d);
                    }
                }
                self.prefetch_next(bus)?;
                self.idle(bus, 2);
                Ok(())
            }
            Ext { size, reg } => {
                let d = self.regs.d[usize::from(reg)];
                let value = match size {
                    Size::Word => sign_extend(d, Size::Byte) & 0xffff,
                    _ => sign_extend(d, Size::Word),
                };
                self.write_operand(bus, Operand::DataReg(reg), size, value, true)?;
                self.set_logic_flags(value, size);
                self.prefetch_next(bus)
            }
            Swap { reg } => {
                let d = self.regs.d[usize::from(reg)].rotate_left(16);
                self.regs.d[usize::from(reg)] = d;
                self.set_logic_flags(d, Size::Long);
                self.prefetch_next(bus)
            }
            Link { reg } => {
                let displacement = self.extension_np(bus)? as i16 as u32;
                let sp = self.regs.sp().wrapping_sub(4);
                // LINK A7 saves the decremented stack pointer
                let value = if reg == 7 {
                    sp
                } else {
                    self.regs.addr(reg.into())
                };
                self.regs.set_sp(sp);
                self.write_long(bus, sp, value, true)?;
                self.regs.set_addr(reg.into(), sp);
                self.regs.set_sp(sp.wrapping_add(displacement));
                self.prefetch_next(bus)
            }
            Unlk { reg } => {
                let sp = self.regs.addr(reg.into());
                self.regs.set_sp(sp);
                let value = self.read_long(bus, sp)?;
                self.regs.set_sp(sp.wrapping_add(4));
                self.regs.set_addr(reg.into(), value);
                self.prefetch_next(bus)
            }
            Trap { vector } => {
                self.idle(bus, 4);
                let return_pc = self.regs.pc.wrapping_add(2);
                self.exception(bus, vector::TRAP_BASE + vector, return_pc)
            }
            Trapv => {
                self.prefetch_next(bus)?;
                if self.regs.sr & sr::V != 0 {
                    let return_pc = self.regs.pc;
                    self.exception(bus, vector::TRAPV, return_pc)?;
                }
                Ok(())
            }
            Rte => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                let sp = self.regs.ssp;
                let new_sr = self.read_word(bus, sp)?;
                let pc = self.read_long(bus, sp.wrapping_add(2))?;
                self.regs.ssp = sp.wrapping_add(6);
                self.regs.set_sr(new_sr);
                self.return_to(bus, pc)
            }
            Rtr => {
                let sp = self.regs.sp();
                let ccr = self.read_word(bus, sp)?;
                let pc = self.read_long(bus, sp.wrapping_add(2))?;
                self.regs.set_sp(sp.wrapping_add(6));
                self.set_ccr(ccr);
                self.return_to(bus, pc)
            }
            Rts => {
                let sp = self.regs.sp();
                let pc = self.read_long(bus, sp)?;
                self.regs.set_sp(sp.wrapping_add(4));
                self.return_to(bus, pc)
            }
            Nop => self.prefetch_next(bus),
            Reset => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                self.idle(bus, 4);
                bus.reset_devices();
                self.idle(bus, 124);
                self.prefetch_next(bus)
            }
            Stop => {
                if !self.regs.supervisor() {
                    return self.privilege_violation(bus);
                }
                // The queue moves on to the next instruction, which is where
                // the interrupt returns
                let value = self.extension_np(bus)?;
                self.regs.set_sr(value);
                self.stopped = true;
                self.prefetch_next(bus)
            }
            Illegal => self.instruction_trap(bus, vector::ILLEGAL_INSTRUCTION),
            LineA => self.instruction_trap(bus, vector::LINE_A),
            LineF => self.instruction_trap(bus, vector::LINE_F),
        }
    }

    // ------------------------------------------------------------ Helpers

    /// Exception whose return address is the faulting instruction.
    fn instruction_trap(&mut self, bus: &mut impl Bus, vector: u8) -> Result<()> {
        self.idle(bus, 4);
        let return_pc = self.regs.pc;
        self.exception(bus, vector, return_pc)
    }

    fn privilege_violation(&mut self, bus: &mut impl Bus) -> Result<()> {
        self.instruction_trap(bus, vector::PRIVILEGE_VIOLATION)
    }

    /// Refills the prefetch queue from the next instruction, as after a
    /// change of SR: two fetches, no internal cycle.
    fn refill(&mut self, bus: &mut impl Bus) -> Result<()> {
        let pc = self.regs.pc.wrapping_add(2);
        self.return_to(bus, pc)
    }

    /// Jumps to `pc` without the internal cycle of a branch (RTS, RTE...).
    fn return_to(&mut self, bus: &mut impl Bus, pc: u32) -> Result<()> {
        self.regs.pc = if pc & 1 != 0 { pc.wrapping_sub(4) } else { pc };
        self.prefetch[0] = self.read_program(bus, pc)?;
        self.prefetch[1] = self.read_program(bus, pc.wrapping_add(2))?;
        Ok(())
    }

    fn push_long(&mut self, bus: &mut impl Bus, value: u32) -> Result<()> {
        let sp = self.regs.sp().wrapping_sub(4);
        self.regs.set_sp(sp);
        self.write_long(bus, sp, value, false)
    }

    fn set_ccr(&mut self, value: u16) {
        self.regs.sr = (self.regs.sr & !sr::CCR) | (value & sr::CCR);
    }

    fn status_op(op: StatusOp, a: u16, b: u16) -> u16 {
        match op {
            StatusOp::Or => a | b,
            StatusOp::And => a & b,
            StatusOp::Eor => a ^ b,
        }
    }

    /// Address of a control mode for JMP and JSR: the extension word is
    /// read from the prefetch queue without refilling it, since the jump
    /// will refill it anyway. Also returns whether an extension word is
    /// still in the queue.
    fn control_address(&mut self, bus: &mut impl Bus, ea: Ea) -> Result<(u32, bool)> {
        Ok(match ea {
            Ea::Indirect(r) => (self.regs.addr(r.into()), false),
            Ea::Disp(r) => {
                self.idle(bus, 2);
                let base = self.regs.addr(r.into());
                (base.wrapping_add(self.extension() as i16 as u32), true)
            }
            Ea::PcDisp => {
                self.idle(bus, 2);
                let base = self.regs.pc.wrapping_add(2);
                (base.wrapping_add(self.extension() as i16 as u32), true)
            }
            Ea::Index(r) => {
                self.idle(bus, 6);
                let base = self.regs.addr(r.into());
                (self.indexed(base, self.extension()), true)
            }
            Ea::PcIndex => {
                self.idle(bus, 6);
                let base = self.regs.pc.wrapping_add(2);
                (self.indexed(base, self.extension()), true)
            }
            Ea::AbsShort => {
                self.idle(bus, 2);
                (self.extension() as i16 as u32, true)
            }
            Ea::AbsLong => {
                let high = self.extension_np(bus)?;
                ((u32::from(high) << 16) | u32::from(self.extension()), true)
            }
            _ => unreachable!("not a control mode: {ea:?}"),
        })
    }

    /// Address of a control mode for LEA and PEA, with the usual prefetches;
    /// the indexed modes take 2 more clocks.
    fn effective_address(&mut self, bus: &mut impl Bus, ea: Ea) -> Result<u32> {
        let indexed = matches!(ea, Ea::Index(_) | Ea::PcIndex);
        let Operand::Memory(address) = self.resolve(bus, ea, Size::Long)? else {
            unreachable!("not a control mode: {ea:?}")
        };
        if indexed {
            self.idle(bus, 2);
        }
        Ok(address)
    }

    /// Condition codes 0-15.
    pub(crate) fn condition(&self, cond: u8) -> bool {
        let sr = self.regs.sr;
        let c = sr & sr::C != 0;
        let v = sr & sr::V != 0;
        let z = sr & sr::Z != 0;
        let n = sr & sr::N != 0;
        match cond {
            0 => true,
            1 => false,
            2 => !c && !z,
            3 => c || z,
            4 => !c,
            5 => c,
            6 => !z,
            7 => z,
            8 => !v,
            9 => v,
            10 => !n,
            11 => n,
            12 => n == v,
            13 => n != v,
            14 => !z && n == v,
            _ => z || n != v,
        }
    }

    // --------------------------------------------------------------- Flags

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

    /// N and Z from the result, V and C cleared.
    pub(crate) fn set_logic_flags(&mut self, value: u32, size: Size) {
        self.set_nz(value, size);
        self.regs.sr &= !(sr::V | sr::C);
    }

    /// `dst + src (+ X)`, with flags.
    fn add(&mut self, size: Size, dst: u32, src: u32, extend: bool, flags: Flags) -> u32 {
        let x = u32::from(extend && self.regs.sr & sr::X != 0);
        let (dst, src) = (dst & mask(size), src & mask(size));
        let wide = u64::from(dst) + u64::from(src) + u64::from(x);
        let result = wide as u32 & mask(size);
        let carry = wide > u64::from(mask(size));
        let overflow = (!(dst ^ src) & (dst ^ result)) & msb(size) != 0;
        self.arithmetic_flags(size, result, carry, overflow, flags);
        result
    }

    /// `dst - src (- X)`, with flags.
    fn sub(&mut self, size: Size, dst: u32, src: u32, extend: bool, flags: Flags) -> u32 {
        let x = u32::from(extend && self.regs.sr & sr::X != 0);
        let (dst, src) = (dst & mask(size), src & mask(size));
        let result = dst.wrapping_sub(src).wrapping_sub(x) & mask(size);
        let borrow = u64::from(src) + u64::from(x) > u64::from(dst);
        let overflow = ((dst ^ src) & (dst ^ result)) & msb(size) != 0;
        self.arithmetic_flags(size, result, borrow, overflow, flags);
        result
    }

    fn arithmetic_flags(
        &mut self,
        size: Size,
        result: u32,
        carry: bool,
        overflow: bool,
        flags: Flags,
    ) {
        self.set_flag(sr::N, result & msb(size) != 0);
        match flags {
            // ADDX, SUBX, NEGX: Z only cleared, for multi-precision chains
            Flags::Extend => {
                if result != 0 {
                    self.regs.sr &= !sr::Z;
                }
            }
            _ => self.set_flag(sr::Z, result == 0),
        }
        self.set_flag(sr::V, overflow);
        self.set_flag(sr::C, carry);
        if flags != Flags::Compare {
            self.set_flag(sr::X, carry);
        }
    }

    // ---------------------------------------------------- ADD, SUB, CMP...

    fn binary(&mut self, op: BinaryOp, size: Size, dst: u32, src: u32) -> u32 {
        match op {
            BinaryOp::Add => self.add(size, dst, src, false, Flags::Normal),
            BinaryOp::Sub => self.sub(size, dst, src, false, Flags::Normal),
            BinaryOp::Cmp => self.sub(size, dst, src, false, Flags::Compare),
            BinaryOp::And | BinaryOp::Or | BinaryOp::Eor => {
                let result = match op {
                    BinaryOp::And => dst & src,
                    BinaryOp::Or => dst | src,
                    _ => dst ^ src,
                } & mask(size);
                self.set_logic_flags(result, size);
                result
            }
        }
    }

    fn op_binary(
        &mut self,
        bus: &mut impl Bus,
        op: BinaryOp,
        size: Size,
        ea: Ea,
        reg: u8,
        to_ea: bool,
    ) -> Result<()> {
        let dn = self.regs.d[usize::from(reg)];
        if !to_ea || matches!(ea, Ea::DataReg(_)) {
            // <ea>,Dn (and EOR Dn,Dn)
            let (target, src, dst) = match (to_ea, ea) {
                (true, Ea::DataReg(r)) => (r, dn, self.regs.d[usize::from(r)]),
                _ => {
                    let (_, value) = self.read_ea(bus, ea, size)?;
                    (reg, value, dn)
                }
            };
            let result = self.binary(op, size, dst, src);
            if op != BinaryOp::Cmp {
                self.write_operand(bus, Operand::DataReg(target), size, result, true)?;
            }
            self.prefetch_next(bus)?;
            if size == Size::Long {
                let extra = if op != BinaryOp::Cmp && !ea.is_memory() {
                    4
                } else {
                    2
                };
                self.idle(bus, extra);
            }
            Ok(())
        } else {
            // Dn,<ea> in memory: read, prefetch, write
            let (operand, value) = self.read_ea(bus, ea, size)?;
            let result = self.binary(op, size, value, dn);
            self.prefetch_next(bus)?;
            self.write_operand(bus, operand, size, result, false)
        }
    }

    fn op_immediate(
        &mut self,
        bus: &mut impl Bus,
        op: ImmediateOp,
        size: Size,
        ea: Ea,
    ) -> Result<()> {
        let src = self.immediate(bus, size)?;
        let op = match op {
            ImmediateOp::Or => BinaryOp::Or,
            ImmediateOp::And => BinaryOp::And,
            ImmediateOp::Sub => BinaryOp::Sub,
            ImmediateOp::Add => BinaryOp::Add,
            ImmediateOp::Eor => BinaryOp::Eor,
            ImmediateOp::Cmp => BinaryOp::Cmp,
        };
        if let Ea::DataReg(r) = ea {
            let result = self.binary(op, size, self.regs.d[usize::from(r)], src);
            if op != BinaryOp::Cmp {
                self.write_operand(bus, Operand::DataReg(r), size, result, true)?;
            }
            self.prefetch_next(bus)?;
            if size == Size::Long {
                self.idle(bus, if op == BinaryOp::Cmp { 2 } else { 4 });
            }
            return Ok(());
        }
        let (operand, value) = self.read_ea(bus, ea, size)?;
        let result = self.binary(op, size, value, src);
        self.prefetch_next(bus)?;
        if op != BinaryOp::Cmp {
            self.write_operand(bus, operand, size, result, false)?;
        }
        Ok(())
    }

    fn op_quick(
        &mut self,
        bus: &mut impl Bus,
        add: bool,
        size: Size,
        data: u8,
        ea: Ea,
    ) -> Result<()> {
        let data = u32::from(data);
        let op = if add { BinaryOp::Add } else { BinaryOp::Sub };
        match ea {
            Ea::AddrReg(r) => {
                // Whole register, no flags
                let a = self.regs.addr(r.into());
                let value = if add {
                    a.wrapping_add(data)
                } else {
                    a.wrapping_sub(data)
                };
                self.regs.set_addr(r.into(), value);
                self.prefetch_next(bus)?;
                self.idle(bus, if size == Size::Long { 2 } else { 4 });
                Ok(())
            }
            Ea::DataReg(r) => {
                let result = self.binary(op, size, self.regs.d[usize::from(r)], data);
                self.write_operand(bus, Operand::DataReg(r), size, result, true)?;
                self.prefetch_next(bus)?;
                if size == Size::Long {
                    self.idle(bus, 4);
                }
                Ok(())
            }
            _ => {
                let (operand, value) = self.read_ea(bus, ea, size)?;
                let result = self.binary(op, size, value, data);
                self.prefetch_next(bus)?;
                self.write_operand(bus, operand, size, result, false)
            }
        }
    }

    fn op_address(
        &mut self,
        bus: &mut impl Bus,
        op: AddressOp,
        size: Size,
        ea: Ea,
        reg: u8,
    ) -> Result<()> {
        let (_, value) = self.read_ea(bus, ea, size)?;
        let src = sign_extend(value, size);
        let a = self.regs.addr(reg.into());
        let extra = match op {
            AddressOp::Add | AddressOp::Sub => {
                let result = if op == AddressOp::Add {
                    a.wrapping_add(src)
                } else {
                    a.wrapping_sub(src)
                };
                self.regs.set_addr(reg.into(), result);
                if size == Size::Long && ea.is_memory() {
                    2
                } else {
                    4
                }
            }
            AddressOp::Cmp => {
                self.sub(Size::Long, a, src, false, Flags::Compare);
                2
            }
        };
        self.prefetch_next(bus)?;
        self.idle(bus, extra);
        Ok(())
    }

    fn op_extend(
        &mut self,
        bus: &mut impl Bus,
        op: ExtendOp,
        size: Size,
        memory: bool,
        src: u8,
        dst: u8,
    ) -> Result<()> {
        if !memory {
            let s = self.regs.d[usize::from(src)];
            let d = self.regs.d[usize::from(dst)];
            let result = self.extend_op(op, size, d, s);
            self.write_operand(bus, Operand::DataReg(dst), size, result, true)?;
            self.prefetch_next(bus)?;
            match (op, size) {
                (ExtendOp::Abcd | ExtendOp::Sbcd, _) => self.idle(bus, 2),
                (_, Size::Long) => self.idle(bus, 4),
                _ => {}
            }
            return Ok(());
        }
        self.idle(bus, 2);
        if size == Size::Long {
            // Low then high word of each operand; the result goes out low
            // word first, around the prefetch
            let s = self.read_predec_long(bus, src)?;
            let d = self.read_predec_long(bus, dst)?;
            let result = self.extend_op(op, size, d, s);
            let address = self.regs.addr(dst.into());
            self.write_word(bus, address.wrapping_add(2), result as u16)?;
            self.prefetch_next(bus)?;
            self.write_word(bus, address, (result >> 16) as u16)
        } else {
            let s = self.read_predec(bus, src, size)?;
            let d = self.read_predec(bus, dst, size)?;
            let result = self.extend_op(op, size, d, s);
            self.prefetch_next(bus)?;
            let address = self.regs.addr(dst.into());
            self.write_sized(bus, address, size, result, true)
        }
    }

    fn read_predec(&mut self, bus: &mut impl Bus, reg: u8, size: Size) -> Result<u32> {
        let address = self
            .regs
            .addr(reg.into())
            .wrapping_sub(Self::step_size(size, reg));
        self.regs.set_addr(reg.into(), address);
        self.read_sized(bus, address, size)
    }

    fn read_predec_long(&mut self, bus: &mut impl Bus, reg: u8) -> Result<u32> {
        let address = self.regs.addr(reg.into()).wrapping_sub(2);
        self.regs.set_addr(reg.into(), address);
        let low = self.read_word(bus, address)?;
        let address = address.wrapping_sub(2);
        self.regs.set_addr(reg.into(), address);
        let high = self.read_word(bus, address)?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }

    fn extend_op(&mut self, op: ExtendOp, size: Size, dst: u32, src: u32) -> u32 {
        match op {
            ExtendOp::Addx => self.add(size, dst, src, true, Flags::Extend),
            ExtendOp::Subx => self.sub(size, dst, src, true, Flags::Extend),
            ExtendOp::Abcd => self.abcd(dst as u8, src as u8),
            ExtendOp::Sbcd => self.sbcd(dst as u8, src as u8),
        }
    }

    // ------------------------------------------------------------------ BCD

    /// Decimal `dst + src + X`, with the undocumented N and V of the 68000.
    fn abcd(&mut self, dst: u8, src: u8) -> u32 {
        let x = u16::from(self.regs.sr & sr::X != 0);
        let (dst, src) = (u16::from(dst), u16::from(src));
        let binary = dst + src + x;
        let mut result = binary;
        if (dst & 0xf) + (src & 0xf) + x > 9 {
            result += 6;
        }
        // The decimal carry comes from the uncorrected sum
        let carry = binary > 0x99;
        if carry {
            result += 0x60;
        }
        let result = result & 0xff;
        self.bcd_flags(result, carry, !binary & result & 0x80 != 0);
        u32::from(result)
    }

    /// Decimal `dst - src - X`.
    fn sbcd(&mut self, dst: u8, src: u8) -> u32 {
        let x = u16::from(self.regs.sr & sr::X != 0);
        let (dst, src) = (u16::from(dst), u16::from(src));
        let binary = dst.wrapping_sub(src).wrapping_sub(x) & 0x1ff;
        let mut result = binary;
        if (dst & 0xf) < (src & 0xf) + x {
            result = result.wrapping_sub(6) & 0x1ff;
        }
        if binary & 0x100 != 0 {
            result = result.wrapping_sub(0x60) & 0x1ff;
        }
        let carry = binary & 0x100 != 0 || result & 0x100 != 0;
        let result = result & 0xff;
        self.bcd_flags(result, carry, binary & !result & 0x80 != 0);
        u32::from(result)
    }

    fn bcd_flags(&mut self, result: u16, carry: bool, overflow: bool) {
        self.set_flag(sr::C, carry);
        self.set_flag(sr::X, carry);
        if result != 0 {
            self.regs.sr &= !sr::Z;
        }
        self.set_flag(sr::N, result & 0x80 != 0);
        self.set_flag(sr::V, overflow);
    }

    // ----------------------------------------------- NEG, CLR, NOT, TST...

    fn unary(&mut self, op: UnaryOp, size: Size, value: u32) -> u32 {
        match op {
            UnaryOp::Negx => self.sub(size, 0, value, true, Flags::Extend),
            UnaryOp::Neg => self.sub(size, 0, value, false, Flags::Normal),
            UnaryOp::Clr => {
                self.set_logic_flags(0, size);
                0
            }
            UnaryOp::Not => {
                let result = !value & mask(size);
                self.set_logic_flags(result, size);
                result
            }
            UnaryOp::Tst => {
                self.set_logic_flags(value, size);
                value
            }
            UnaryOp::Nbcd => self.sbcd(0, value as u8),
            UnaryOp::Tas => {
                self.set_logic_flags(value, Size::Byte);
                value | 0x80
            }
        }
    }

    fn op_unary(&mut self, bus: &mut impl Bus, op: UnaryOp, size: Size, ea: Ea) -> Result<()> {
        if let Ea::DataReg(r) = ea {
            let result = self.unary(op, size, self.regs.d[usize::from(r)] & mask(size));
            if op != UnaryOp::Tst {
                self.write_operand(bus, Operand::DataReg(r), size, result, true)?;
            }
            self.prefetch_next(bus)?;
            if (size == Size::Long && op != UnaryOp::Tst) || op == UnaryOp::Nbcd {
                self.idle(bus, 2);
            }
            return Ok(());
        }
        let (operand, value) = self.read_ea(bus, ea, size)?;
        let result = self.unary(op, size, value);
        match op {
            UnaryOp::Tst => self.prefetch_next(bus),
            UnaryOp::Tas => {
                // Indivisible read-modify-write cycle, then the prefetch
                self.idle(bus, 2);
                self.write_operand(bus, operand, size, result, false)?;
                self.prefetch_next(bus)
            }
            _ => {
                self.prefetch_next(bus)?;
                self.write_operand(bus, operand, size, result, false)
            }
        }
    }

    // ----------------------------------------------------- Shifts, rotates

    fn shift(&mut self, op: ShiftOp, left: bool, size: Size, value: u32, count: u32) -> u32 {
        let top = msb(size);
        let x = self.regs.sr & sr::X != 0;
        let mut value = value & mask(size);
        let mut carry = false;
        let mut overflow = false;
        let mut extend = x;
        for _ in 0..count {
            let out = if left {
                value & top != 0
            } else {
                value & 1 != 0
            };
            let fill = match (op, left) {
                (ShiftOp::Arithmetic, false) => value & top != 0,
                (ShiftOp::Arithmetic | ShiftOp::Logical, _) => false,
                (ShiftOp::Rotate, _) => out,
                (ShiftOp::RotateExtend, _) => extend,
            };
            let before = value;
            value = if left {
                ((value << 1) & mask(size)) | u32::from(fill)
            } else {
                (value >> 1) | if fill { top } else { 0 }
            };
            // ASL: V when the sign bit changes at any point
            if op == ShiftOp::Arithmetic && left && (before ^ value) & top != 0 {
                overflow = true;
            }
            carry = out;
            if op != ShiftOp::Rotate {
                extend = out;
            }
        }
        // ASR past the operand size: the 68000 leaves C and X clear
        if op == ShiftOp::Arithmetic && !left && count > 8 * size.bytes() {
            carry = false;
            extend = false;
        }
        self.set_nz(value, size);
        self.set_flag(sr::V, overflow);
        if count == 0 {
            // C cleared, or a copy of X for ROXL/ROXR; X unchanged
            self.set_flag(sr::C, op == ShiftOp::RotateExtend && x);
        } else {
            self.set_flag(sr::C, carry);
            if op != ShiftOp::Rotate {
                self.set_flag(sr::X, extend);
            }
        }
        value
    }

    // ---------------------------------------------------- Bit operations

    fn op_bit(&mut self, bus: &mut impl Bus, op: BitOp, bit: BitNumber, ea: Ea) -> Result<()> {
        let number = match bit {
            BitNumber::Immediate => u32::from(self.extension_np(bus)?),
            BitNumber::Register(r) => self.regs.d[usize::from(r)],
        };
        let apply = |value: u32, bit: u32| match op {
            BitOp::Test => value,
            BitOp::Change => value ^ (1 << bit),
            BitOp::Clear => value & !(1 << bit),
            BitOp::Set => value | (1 << bit),
        };
        if let Ea::DataReg(r) = ea {
            let bit = number & 31;
            let value = self.regs.d[usize::from(r)];
            self.set_flag(sr::Z, value & (1 << bit) == 0);
            self.regs.d[usize::from(r)] = apply(value, bit);
            self.prefetch_next(bus)?;
            let high = bit >= 16;
            let extra = match (op, high) {
                (BitOp::Test, _) | (BitOp::Change | BitOp::Set, false) => 2,
                (BitOp::Change | BitOp::Set, true) | (BitOp::Clear, false) => 4,
                (BitOp::Clear, true) => 6,
            };
            self.idle(bus, extra);
            return Ok(());
        }
        let bit = number & 7;
        let (operand, value) = self.read_ea(bus, ea, Size::Byte)?;
        self.set_flag(sr::Z, value & (1 << bit) == 0);
        self.prefetch_next(bus)?;
        if op == BitOp::Test {
            if ea == Ea::Immediate {
                self.idle(bus, 2);
            }
            return Ok(());
        }
        self.write_operand(bus, operand, Size::Byte, apply(value, bit), false)
    }

    // --------------------------------------------------------------- MOVEP

    fn op_movep(
        &mut self,
        bus: &mut impl Bus,
        size: Size,
        to_memory: bool,
        data_reg: u8,
        addr_reg: u8,
    ) -> Result<()> {
        let displacement = self.extension_np(bus)? as i16 as u32;
        let address = self.regs.addr(addr_reg.into()).wrapping_add(displacement);
        let bytes: u32 = if size == Size::Long { 4 } else { 2 };
        let d = usize::from(data_reg);
        if to_memory {
            for i in 0..bytes {
                let byte = (self.regs.d[d] >> (8 * (bytes - 1 - i))) as u8;
                self.write_byte(bus, address.wrapping_add(2 * i), byte)?;
            }
        } else {
            let mut value = 0;
            for i in 0..bytes {
                let byte = self.read_byte(bus, address.wrapping_add(2 * i))?;
                value = (value << 8) | u32::from(byte);
            }
            self.regs.d[d] = (self.regs.d[d] & !mask(size)) | value;
        }
        self.prefetch_next(bus)
    }

    // --------------------------------------------------------------- MOVEM

    /// Value of register `index` 0-15: D0-D7 then A0-A7.
    fn register(&self, index: usize) -> u32 {
        if index < 8 {
            self.regs.d[index]
        } else {
            self.regs.addr(index - 8)
        }
    }

    fn set_register(&mut self, index: usize, value: u32) {
        if index < 8 {
            self.regs.d[index] = value;
        } else {
            self.regs.set_addr(index - 8, value);
        }
    }

    fn op_movem_store(&mut self, bus: &mut impl Bus, size: Size, ea: Ea) -> Result<()> {
        let list = self.extension_np(bus)?;
        let step = if size == Size::Long { 4 } else { 2 };
        if let Ea::PreDec(r) = ea {
            // Bit 0 is A7, bit 15 D0; registers are stored from A7 down
            let mut address = self.regs.addr(r.into());
            for i in 0..16 {
                if list & (1 << i) == 0 {
                    continue;
                }
                let value = self.register(15 - i);
                address = address.wrapping_sub(step);
                if size == Size::Long {
                    self.write_word(bus, address.wrapping_add(2), value as u16)?;
                    self.write_word(bus, address, (value >> 16) as u16)?;
                } else {
                    self.write_word(bus, address, value as u16)?;
                }
            }
            self.regs.set_addr(r.into(), address);
            return self.prefetch_next(bus);
        }
        let Operand::Memory(mut address) = self.resolve(bus, ea, size)? else {
            unreachable!("MOVEM to {ea:?}")
        };
        for i in 0..16 {
            if list & (1 << i) == 0 {
                continue;
            }
            let value = self.register(i);
            self.write_sized(bus, address, size, value, true)?;
            address = address.wrapping_add(step);
        }
        self.prefetch_next(bus)
    }

    fn op_movem_load(&mut self, bus: &mut impl Bus, size: Size, ea: Ea) -> Result<()> {
        let list = self.extension_np(bus)?;
        let step = if size == Size::Long { 4 } else { 2 };
        let mut address = match ea {
            Ea::PostInc(r) => self.regs.addr(r.into()),
            _ => {
                let Operand::Memory(address) = self.resolve(bus, ea, size)? else {
                    unreachable!("MOVEM from {ea:?}")
                };
                address
            }
        };
        for i in 0..16 {
            if list & (1 << i) == 0 {
                continue;
            }
            let value = match self.read_sized(bus, address, size) {
                Ok(value) => value,
                Err(error) => {
                    // An odd (An)+ faults on the first word, An already
                    // moved past it
                    if let Ea::PostInc(r) = ea {
                        self.regs.set_addr(r.into(), address.wrapping_add(2));
                    }
                    return Err(error);
                }
            };
            self.set_register(i, sign_extend(value, size));
            address = address.wrapping_add(step);
        }
        // One more word is read, and thrown away
        self.read_word(bus, address)?;
        if let Ea::PostInc(r) = ea {
            self.regs.set_addr(r.into(), address);
        }
        self.prefetch_next(bus)
    }

    // ------------------------------------------------------------ Branches

    fn op_branch(&mut self, bus: &mut impl Bus, cond: u8, displacement: i8) -> Result<()> {
        let base = self.regs.pc.wrapping_add(2);
        if self.condition(cond) {
            let offset = if displacement == 0 {
                self.extension() as i16 as u32
            } else {
                displacement as i32 as u32
            };
            self.idle(bus, 2);
            return self.jump(bus, base.wrapping_add(offset));
        }
        self.idle(bus, 4);
        if displacement == 0 {
            self.np(bus)?;
        }
        self.prefetch_next(bus)
    }

    fn op_dbcc(&mut self, bus: &mut impl Bus, cond: u8, reg: u8) -> Result<()> {
        if self.condition(cond) {
            self.idle(bus, 4);
            self.np(bus)?;
            return self.prefetch_next(bus);
        }
        self.idle(bus, 2);
        let counter = (self.regs.d[usize::from(reg)] as u16).wrapping_sub(1);
        let d = &mut self.regs.d[usize::from(reg)];
        *d = (*d & 0xffff_0000) | u32::from(counter);
        let target = self
            .regs
            .pc
            .wrapping_add(2)
            .wrapping_add(self.extension() as i16 as u32);
        if counter != 0xffff {
            self.jump(bus, target)
        } else {
            // The branch target is fetched, then thrown away
            self.read_program(bus, target)?;
            self.np(bus)?;
            self.prefetch_next(bus)
        }
    }

    // ------------------------------------------------------ CHK, MUL, DIV

    fn op_chk(&mut self, bus: &mut impl Bus, ea: Ea, reg: u8) -> Result<()> {
        let (_, bound) = self.read_ea(bus, ea, Size::Word)?;
        let bound = bound as u16 as i16;
        let value = self.regs.d[usize::from(reg)] as u16 as i16;
        self.prefetch_next(bus)?;
        // N: unchanged when in bounds; the upper bound is checked first
        self.set_flag(sr::Z, value == 0);
        self.regs.sr &= !(sr::V | sr::C);
        let trap = if value > bound {
            self.set_flag(sr::N, value < 0);
            self.idle(bus, 4);
            true
        } else {
            self.idle(bus, 6);
            if value < 0 {
                self.set_flag(sr::N, true);
            }
            value < 0
        };
        if trap {
            let return_pc = self.regs.pc;
            self.exception(bus, vector::CHK, return_pc)?;
        }
        Ok(())
    }

    fn op_multiply(&mut self, bus: &mut impl Bus, signed: bool, ea: Ea, reg: u8) -> Result<()> {
        let (_, src) = self.read_ea(bus, ea, Size::Word)?;
        let d = self.regs.d[usize::from(reg)];
        let (result, ones) = if signed {
            let product = i32::from(src as u16 as i16) * i32::from(d as u16 as i16);
            // Transitions between adjacent bits, with a 0 below bit 0
            let pairs = (src << 1) ^ src;
            (product as u32, (pairs & 0xffff).count_ones())
        } else {
            ((src & 0xffff) * (d & 0xffff), (src & 0xffff).count_ones())
        };
        self.regs.d[usize::from(reg)] = result;
        self.set_logic_flags(result, Size::Long);
        self.prefetch_next(bus)?;
        self.idle(bus, 34 + 2 * ones);
        Ok(())
    }

    fn op_divide(&mut self, bus: &mut impl Bus, signed: bool, ea: Ea, reg: u8) -> Result<()> {
        let (_, src) = self.read_ea(bus, ea, Size::Word)?;
        let divisor = src as u16;
        let dividend = self.regs.d[usize::from(reg)];
        if divisor == 0 {
            // N, Z, V, C cleared, no prefetch. The return address (PC - 2)
            // comes from the only zero divisor case of SingleStepTests.
            self.regs.sr &= !(sr::N | sr::Z | sr::V | sr::C);
            self.idle(bus, 8);
            let return_pc = self.regs.pc.wrapping_sub(2);
            return self.exception(bus, vector::ZERO_DIVIDE, return_pc);
        }
        let clocks = if signed {
            divs_clocks(dividend as i32, divisor as i16)
        } else {
            divu_clocks(dividend, divisor)
        };
        self.idle(bus, clocks - 4);
        let result = if signed {
            // Overflow when the absolute quotient needs 16 bits, -32768
            // included
            let quotient = i64::from(dividend as i32) / i64::from(divisor as i16);
            let remainder = i64::from(dividend as i32) % i64::from(divisor as i16);
            (quotient.unsigned_abs() < 0x8000)
                .then_some(((remainder as u32) << 16) | (quotient as u32 & 0xffff))
        } else {
            let quotient = dividend / u32::from(divisor);
            let remainder = dividend % u32::from(divisor);
            (quotient <= 0xffff).then_some((remainder << 16) | quotient)
        };
        self.regs.sr &= !sr::C;
        match result {
            Some(value) => {
                self.regs.d[usize::from(reg)] = value;
                self.set_nz(value, Size::Word);
                self.regs.sr &= !sr::V;
            }
            // N and Z keep their previous values
            None => self.regs.sr |= sr::V,
        }
        self.prefetch_next(bus)
    }
}

/// How an addition or a subtraction updates the flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flags {
    Normal,
    /// X untouched (CMP)
    Compare,
    /// Z only cleared (ADDX, SUBX, NEGX)
    Extend,
}

/// Clocks of DIVU, effective address excluded (after Jorge Cwik).
fn divu_clocks(dividend: u32, divisor: u16) -> u32 {
    if dividend >> 16 >= u32::from(divisor) {
        return 10;
    }
    let mut clocks = 38;
    let hdivisor = u32::from(divisor) << 16;
    let mut dividend = dividend;
    for _ in 0..15 {
        let previous = dividend;
        dividend <<= 1;
        if (previous as i32) < 0 {
            dividend = dividend.wrapping_sub(hdivisor);
        } else if dividend >= hdivisor {
            dividend -= hdivisor;
            clocks += 1;
        } else {
            clocks += 2;
        }
    }
    clocks * 2
}

/// Clocks of DIVS, effective address excluded (after Jorge Cwik, with the
/// overflow test on 15 bits, as measured by SingleStepTests).
fn divs_clocks(dividend: i32, divisor: i16) -> u32 {
    let mut clocks = 6;
    if dividend < 0 {
        clocks += 1;
    }
    let absolute = dividend.unsigned_abs();
    let abs_divisor = u32::from(divisor.unsigned_abs());
    if absolute >> 15 >= abs_divisor {
        return (clocks + 2) * 2;
    }
    let mut quotient = absolute / abs_divisor;
    clocks += 55;
    if divisor >= 0 {
        if dividend >= 0 {
            clocks -= 1;
        } else {
            clocks += 1;
        }
    }
    for _ in 0..15 {
        if (quotient as i16) >= 0 {
            clocks += 1;
        }
        quotient <<= 1;
    }
    clocks * 2
}

impl Cpu {
    // ---------------------------------------------------------------- MOVE

    /// MOVE: flags are set as soon as the source is read, before the
    /// destination is written. `-(An)` takes the next prefetch before the
    /// write, `(xxx).l` writes as soon as the low word of the address is in
    /// the prefetch queue.
    fn op_move(&mut self, bus: &mut impl Bus, size: Size, src: Ea, dst: Ea) -> Result<()> {
        let (_, value) = self.read_ea(bus, src, size)?;
        self.set_logic_flags(value, size);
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
