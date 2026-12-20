//! Line 4: unary operations, register transfers, stack and privileged control.
use super::{alu::Arithmetic::*, *};

impl M68k {
    pub(super) fn misc(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        let y = usize::from(op & 7);
        if op & 0x100 != 0 {
            if op & 64 != 0 {
                self.r[x + 8] = self.address(bus, op, Long);
                return Ok(());
            }
            let value = self.r[x] as i16;
            let bound = self.source(bus, op, Word)? as i16;
            self.sr &= !(C | V);
            self.flag(Z, value == 0);
            if value < 0 {
                self.sr |= N;
                self.ticks += 2 * CLOCK;
            } else if value <= bound {
                self.ticks += 10 * CLOCK;
                return Ok(());
            }
            return Err(Fault::Exception(6));
        }
        match op {
            0x40c0..=0x40ff => {
                let ea = self.ea(bus, op, Word);
                self.store(bus, ea, Word, self.sr.into())
            }
            0x44c0..=0x44ff => {
                let ccr = self.source(bus, op, Word)? as u16;
                self.sr = (self.sr & !CCR) | (ccr & CCR);
                Ok(())
            }
            0x46c0..=0x46ff => {
                self.supervisor()?;
                let sr = self.source(bus, op, Word)?;
                self.load_sr(bus, sr as u16)?;
                Ok(())
            }
            0x4800..=0x483f => {
                let ea = self.ea(bus, op, Byte);
                let src = self.load(bus, ea, Byte)?;
                let write = src != 0 || self.sr & X != 0;
                let result = self.decimal(false, 0, src);
                if write {
                    self.store(bus, ea, Byte, result)?;
                }
                Ok(())
            }
            0x4840..=0x4847 => {
                self.r[y] = self.logic(Long, self.r[y].rotate_left(16));
                Ok(())
            }
            0x4848..=0x487f => {
                let addr = self.address(bus, op, Long);
                self.push(bus, Long, addr)
            }
            0x4880..=0x4887 | 0x48c0..=0x48c7 => {
                let (src, dst) = if op & 64 == 0 {
                    (Byte, Word)
                } else {
                    (Word, Long)
                };
                let value = self.logic(dst, src.extend(self.r[y]));
                self.put(y, dst, value);
                Ok(())
            }
            0x4888..=0x48ff | 0x4c80..=0x4cff => self.movem(bus, op, y + 8),
            0x4ac0..=0x4aff => {
                let ea = self.ea(bus, op, Byte);
                let value = self.load(bus, ea, Byte)?;
                self.logic(Byte, value);
                // The Mega Drive bus inhibits the TAS memory writeback.
                if let Ea::Reg(r) = ea {
                    self.r[r] |= 128;
                }
                Ok(())
            }
            0x4e40..=0x4e7f => self.system(bus, op, y + 8),
            0x4e80..=0x4eff => {
                let target = self.address(bus, op, Long);
                if op & 64 == 0 {
                    self.push(bus, Long, self.pc)?;
                }
                self.pc = target;
                Ok(())
            }
            _ => self.unary(bus, op),
        }
    }

    fn unary(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        let size = Size::decode(op);
        let ea = self.ea(bus, op, size);
        let kind = (op >> 8) & 15;
        if kind == 2 {
            self.store(bus, ea, size, 0)?;
            self.logic(size, 0);
            return Ok(());
        }
        let value = self.load(bus, ea, size)?;
        let result = match kind {
            0 => self.arithmetic(SubX, size, 0, value),
            4 => self.arithmetic(Sub, size, 0, value),
            6 => self.logic(size, !value),
            _ => {
                self.logic(size, value);
                return Ok(());
            }
        };
        self.store(bus, ea, size, result)
    }

    fn movem(&mut self, bus: &mut impl Bus, op: u16, reg: usize) -> Exec {
        let list = self.fetch(bus);
        let size = if op & 64 == 0 { Word } else { Long };
        let read = op & 0x400 != 0;
        let pre = op & 56 == 32;
        let post = op & 56 == 24;
        let mut addr = if pre || post {
            self.r[reg]
        } else {
            self.address(bus, op, size)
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
                    // Only the transfers themselves use program-space alignment;
                    // the trailing data read below sees the original low bit.
                    let source = if op & 63 >= 58 { addr & !1 } else { addr };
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
            self.ticks += u64::from(cost) * CLOCK;
        }
        Ok(())
    }

    fn system(&mut self, bus: &mut impl Bus, op: u16, reg: usize) -> Exec {
        if (0x4e60..=0x4e70).contains(&op) || matches!(op, 0x4e72 | 0x4e73) {
            self.supervisor()?;
        }
        match op {
            0x4e40..=0x4e4f => return Err(Fault::Exception(32 + (op & 15) as u8)),
            0x4e50..=0x4e57 => {
                self.r[SP] = self.r[SP].wrapping_sub(4);
                self.write(bus, self.r[SP], Long, self.r[reg])?;
                self.r[reg] = self.r[SP];
                self.r[SP] = self.r[SP].wrapping_add(self.fetch(bus) as i16 as u32);
            }
            0x4e58..=0x4e5f => {
                self.r[SP] = self.r[reg];
                self.r[reg] = self.pop(bus, Long)?;
            }
            0x4e60..=0x4e67 => self.other_sp = self.r[reg],
            0x4e68..=0x4e6f => self.r[reg] = self.other_sp,
            0x4e70 => {
                self.ticks += 132 * CLOCK;
                self.refresh += REFRESH;
            }
            0x4e71 => {}
            0x4e72 => {
                let sr = self.fetch(bus);
                self.stopped = true;
                self.load_sr(bus, sr)?;
            }
            0x4e73 => {
                let sr = self.pop(bus, Word)?;
                self.pc = self.pop(bus, Long)?;
                self.load_sr(bus, sr as u16)?;
                self.address_frame = false;
                self.non_instruction = false;
            }
            0x4e75 => self.pc = self.pop(bus, Long)?,
            0x4e76 => {
                if self.sr & V != 0 {
                    return Err(Fault::Exception(7));
                }
                self.ticks += 4 * CLOCK;
            }
            0x4e77 => {
                let ccr = self.pop(bus, Word)? as u16;
                self.sr = (self.sr & !CCR) | (ccr & CCR);
                self.pc = self.pop(bus, Long)?;
            }
            _ => return Err(Fault::Exception(4)),
        }
        Ok(())
    }
}
