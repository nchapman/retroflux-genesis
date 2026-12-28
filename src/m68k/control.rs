//! Line 4: unary operations, register transfers, stack and privileged control.
use super::{alu::Arithmetic::*, *};
use retroflux_cpu::decoder;

impl<const SUB: bool> Cpu<SUB> {
    #[decoder(16)]
    pub(super) fn misc(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        match op {
            Lea("0100 x:r3 1 11 ......") => {
                self.r[x + 8] = self.address(bus, op);
                Ok(())
            }
            Chk("0100 x:r3 1 10 ......") => {
                let value = self.r[x] as i16;
                let bound = self.source(bus, op, Word)? as i16;
                self.sr &= !(C | V);
                self.flag(Z, value == 0);
                if value < 0 {
                    self.sr |= N;
                    self.ticks += 2 * Self::CLOCK;
                } else if value <= bound {
                    self.ticks += 10 * Self::CLOCK;
                    return Ok(());
                }
                Err(Fault::Check)
            }
            NegxOrFromSr("0100 0000 width:b2 ......") => {
                if width != 3 {
                    return self.unary(bus, op, Size::decode(width), SubX);
                }
                let ea = self.ea(bus, op, Word);
                self.store(bus, ea, self.sr.into())
            }
            Clr("0100 0010 width:b2 ......") => {
                let size = Size::decode(width);
                let ea = self.ea(bus, op, size);
                self.store(bus, ea, 0)?;
                self.logic(size, 0);
                Ok(())
            }
            NegOrToCcr("0100 0100 width:b2 ......") => {
                if width != 3 {
                    return self.unary(bus, op, Size::decode(width), Sub);
                }
                let ccr = self.source(bus, op, Word)? as u16;
                self.sr = (self.sr & !CCR) | (ccr & CCR);
                Ok(())
            }
            NotOrToSr("0100 0110 width:b2 ......") => {
                if width != 3 {
                    let size = Size::decode(width);
                    let ea = self.ea(bus, op, size);
                    let value = self.load(bus, ea)?;
                    let result = self.logic(size, !value);
                    return self.store(bus, ea, result);
                }
                self.supervisor()?;
                let sr = self.source(bus, op, Word)?;
                self.load_sr(bus, sr as u16)
            }
            Nbcd("0100 1000 00 ......") => {
                let ea = self.ea(bus, op, Byte);
                let src = self.load(bus, ea)?;
                let write = src != 0 || self.sr & X != 0;
                let result = self.decimal(false, 0, src);
                if write {
                    self.store(bus, ea, result)?;
                }
                Ok(())
            }
            SwapOrPea("0100 1000 01 mode:b3 y:r3") => {
                if mode == 0 {
                    self.r[y] = self.logic(Long, self.r[y].rotate_left(16));
                    return Ok(());
                }
                let addr = self.address(bus, op);
                self.push(bus, Long, addr)
            }
            ExtOrMovem("0100 1 read:bool 00 1 long:bool mode:b3 y:r3") => {
                let (src, dst) = if long { (Word, Long) } else { (Byte, Word) };
                if mode != 0 {
                    return self.movem(bus, op, y + 8, dst, read);
                }
                let value = self.logic(dst, src.extend(self.r[y]));
                self.put(y, dst, value);
                Ok(())
            }
            TstOrTas("0100 1010 width:b2 ......") => {
                let size = if width == 3 {
                    Byte
                } else {
                    Size::decode(width)
                };
                let ea = self.ea(bus, op, size);
                let value = self.load(bus, ea)?;
                self.logic(size, value);
                match ea {
                    Ea::Reg(r, _) if width == 3 => self.r[r] |= 128,
                    // The Mega Drive bus inhibits the TAS memory writeback.
                    _ if width == 3 && SUB => self.store(bus, ea, value | 128)?,
                    _ => (),
                }
                Ok(())
            }
            System("0100 1110 01 ......") => self.system(bus, op),
            JsrOrJmp("0100 1110 1 jump:bool ......") => {
                let target = self.address(bus, op);
                self.jump(bus, target, !jump)
            }
            _ => Err(Fault::Illegal),
        }
    }

    // JSR and BSR stack the PC after any extensions. A fault during the
    // push must leave that PC, not the target, in the address-error frame.
    pub(super) fn jump(&mut self, bus: &mut impl Bus, target: u32, link: bool) -> Exec {
        if link {
            self.push(bus, Long, self.pc)?;
        }
        self.pc = target;
        Ok(())
    }

    fn unary(&mut self, bus: &mut impl Bus, op: u16, size: Size, kind: alu::Arithmetic) -> Exec {
        let ea = self.ea(bus, op, size);
        let value = self.load(bus, ea)?;
        let result = self.arithmetic(kind, size, 0, value);
        self.store(bus, ea, result)
    }

    fn movem(&mut self, bus: &mut impl Bus, op: u16, reg: usize, size: Size, read: bool) -> Exec {
        let list = self.fetch(bus);
        let pre = op & 56 == 32;
        let post = op & 56 == 24;
        let mut addr = if pre || post {
            self.r[reg]
        } else {
            self.address(bus, op)
        };
        for bit in 0..16 {
            if list & (1 << bit) == 0 {
                continue;
            }
            if pre {
                addr = addr.wrapping_sub(size as u32);
                let value = self.r[15 - bit];
                if size == Long {
                    self.write_reverse(bus, addr, value)?;
                } else {
                    self.write(bus, addr, size, value)?;
                }
            } else {
                if read {
                    let source = size.data_address(op, addr);
                    self.r[bit] = size.extend(self.read(bus, source, size)?);
                } else {
                    self.write(bus, addr, size, self.r[bit])?;
                }
                addr = addr.wrapping_add(size as u32);
            }
        }
        if pre || post {
            self.r[reg] = addr;
        }
        if read {
            // A final unused word is fetched even with an empty mask.
            self.read(bus, addr, Word)?;
        }
        let cost = 2 * size as u32 * list.count_ones();
        if size == Long {
            self.variable_cycles(cost);
        } else {
            self.ticks += u64::from(cost) * Self::CLOCK;
        }
        Ok(())
    }

    #[decoder(16)]
    fn system(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        match op {
            Trap("0100 1110 0100 n:b4") => Err(Fault::Trap(n)),
            Link("0100 1110 0101 0 y:r3") => {
                let reg = 8 + y;
                let addr = self.predecrement(SP, Long);
                self.write(bus, addr, Long, self.r[reg])?;
                self.r[reg] = self.r[SP];
                self.r[SP] = self.displaced(bus, self.r[SP]);
                Ok(())
            }
            Unlink("0100 1110 0101 1 y:r3") => {
                let reg = 8 + y;
                self.r[SP] = self.r[reg];
                self.r[reg] = self.pop(bus, Long)?;
                Ok(())
            }
            MoveUsp("0100 1110 0110 from_usp:bool y:r3") => {
                self.supervisor()?;
                if from_usp {
                    self.r[8 + y] = self.other_sp;
                } else {
                    self.other_sp = self.r[8 + y];
                }
                Ok(())
            }
            Reset(0x4e70) => {
                self.supervisor()?;
                self.unwatch();
                self.ticks += 132 * Self::CLOCK;
                self.refresh += Self::REFRESH;
                Ok(())
            }
            Nop(0x4e71) => Ok(()),
            Stop(0x4e72) => {
                self.supervisor()?;
                let sr = self.fetch(bus);
                self.stopped = true;
                self.load_sr(bus, sr)
            }
            Rte(0x4e73) => {
                self.supervisor()?;
                let sr = self.pop(bus, Word)?;
                self.pc = self.pop(bus, Long)?;
                self.load_sr(bus, sr as u16)?;
                self.address_frame = false;
                self.non_instruction = false;
                Ok(())
            }
            Rts(0x4e75) => {
                self.pc = self.pop(bus, Long)?;
                Ok(())
            }
            Trapv(0x4e76) => {
                if self.sr & V != 0 {
                    return Err(Fault::TrapV);
                }
                self.ticks += 4 * Self::CLOCK;
                Ok(())
            }
            Rtr(0x4e77) => {
                let ccr = self.pop(bus, Word)? as u16;
                self.sr = (self.sr & !CCR) | (ccr & CCR);
                self.pc = self.pop(bus, Long)?;
                Ok(())
            }
            _ => Err(Fault::Illegal),
        }
    }
}
