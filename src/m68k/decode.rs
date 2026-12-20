//! Decode after timing::cycles has rejected invalid size and mode combinations.
use super::{alu::Arithmetic::*, *};

impl M68k {
    pub(super) fn execute(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        let x = usize::from((op >> 9) & 7);
        match op >> 12 {
            0 => self.group_zero(bus, op, x),
            1..=3 => self.move_data(bus, op),
            4 => self.misc(bus, op, x),
            5 => self.quick(bus, op, x),
            6 => self.branch(bus, op),
            7 => {
                self.r[x] = self.logic(Long, op as i8 as u32);
                Ok(())
            }
            10 => Err(Fault::Exception(10)),
            14 => self.shift(bus, op),
            15 => Err(Fault::Exception(11)),
            _ => self.binary(bus, op, x),
        }
    }

    fn group_zero(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        if op & 0x138 == 0x108 {
            return self.movep(bus, op, x);
        }
        if op & 0x100 != 0 || x == 4 {
            return self.bit(bus, op, x);
        }
        if op & 63 == 60 {
            let full = op & 64 != 0;
            if full {
                self.supervisor()?;
            }
            let value = self.fetch(bus);
            let sr = match x {
                0 => self.sr | value,
                1 => self.sr & value,
                _ => self.sr ^ value,
            };
            if full {
                return self.load_sr(bus, sr);
            }
            self.sr = self.sr & !CCR | sr & CCR;
            return Ok(());
        }
        let size = Size::decode(op);
        let src = self.immediate(bus, size);
        let ea = self.ea(bus, op, size);
        let dst = self.load(bus, ea, size)?;
        let result = match x {
            0 => self.logic(size, dst | src),
            1 => self.logic(size, dst & src),
            2 => self.arithmetic(Sub, size, dst, src),
            3 => self.arithmetic(Add, size, dst, src),
            5 => self.logic(size, dst ^ src),
            _ => {
                self.arithmetic(Compare, size, dst, src);
                return Ok(());
            }
        };
        self.store(bus, ea, size, result)
    }

    fn movep(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        let size = if op & 64 != 0 { Long } else { Word };
        let mut addr = self.address(bus, 40 | (op & 7), size);
        let mut result = 0;
        for i in (0..size as u32).rev() {
            if op & 128 != 0 {
                self.write(bus, addr, Byte, self.r[x] >> (8 * i))?;
            } else {
                result = result << 8 | self.read(bus, addr, Byte)?;
            }
            addr = addr.wrapping_add(2);
        }
        if op & 128 == 0 {
            self.put(x, size, result);
        }
        Ok(())
    }

    fn bit(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        let index = if op & 0x100 != 0 {
            self.r[x]
        } else {
            u32::from(self.fetch(bus))
        };
        let size = if op & 63 < 8 { Long } else { Byte };
        let mask = 1 << (index & (8 * size as u32 - 1));
        let ea = self.ea(bus, op, size);
        let dst = self.load(bus, ea, size)?;
        self.flag(Z, dst & mask == 0);
        let result = match (op >> 6) & 3 {
            0 => return Ok(()),
            1 => dst ^ mask,
            2 => dst & !mask,
            _ => dst | mask,
        };
        if mask > 0xffff {
            self.ticks += 2 * CLOCK;
        }
        self.store(bus, ea, size, result)
    }

    fn move_data(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        let size = match op >> 12 {
            1 => Byte,
            2 => Long,
            _ => Word,
        };
        let src = self.source(bus, op, size)?;
        let code = ((op >> 3) & 56) | ((op >> 9) & 7);
        if (8..16).contains(&code) {
            self.r[code as usize] = size.extend(src);
            return Ok(());
        }
        let ea = self.ea(bus, code, size);
        self.logic(size, src);
        if size == Long && (32..40).contains(&code) {
            return self.write_reverse(bus, self.r[8 + (code & 7) as usize], src);
        }
        self.store(bus, ea, size, src)
    }

    fn quick(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        if op & 0xc0 == 0xc0 {
            return self.conditional(bus, op);
        }
        let src = if x == 0 { 8 } else { x as u32 };
        let sub = op & 0x100 != 0;
        if op & 56 == 8 {
            let dst = &mut self.r[8 + (op & 7) as usize];
            *dst = if sub {
                dst.wrapping_sub(src)
            } else {
                dst.wrapping_add(src)
            };
            return Ok(());
        }
        let size = Size::decode(op);
        let ea = self.ea(bus, op, size);
        let dst = self.load(bus, ea, size)?;
        let result = self.arithmetic(if sub { Sub } else { Add }, size, dst, src);
        self.store(bus, ea, size, result)
    }

    fn conditional(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        let cc = (op >> 8) & 15;
        let yes = self.condition(cc);
        if op & 56 == 8 {
            if !yes {
                let r = (op & 7) as usize;
                let count = (self.r[r] as u16).wrapping_sub(1);
                self.put(r, Word, count.into());
                if count != 0xffff {
                    self.pc = self.pc.wrapping_add(self.fetch(bus) as i16 as u32);
                    self.ticks = self.ticks.wrapping_sub(2 * CLOCK);
                    return Ok(());
                }
                self.ticks += 2 * CLOCK;
            }
            self.pc = self.pc.wrapping_add(2);
            return Ok(());
        }
        if yes && cc > 1 && op & 63 < 8 {
            self.ticks += 2 * CLOCK;
        }
        let ea = self.ea(bus, op, Byte);
        self.store(bus, ea, Byte, if yes { 255 } else { 0 })
    }

    fn branch(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        let cc = (op >> 8) & 15;
        let word = op as u8 == 0;
        if cc != 1 && !self.condition(cc) {
            if word {
                self.pc = self.pc.wrapping_add(2);
                self.ticks += 2 * CLOCK;
            } else {
                self.ticks = self.ticks.wrapping_sub(2 * CLOCK);
            }
            return Ok(());
        }
        let base = self.pc;
        let disp = if word {
            self.fetch(bus) as i16 as u32
        } else {
            op as i8 as u32
        };
        if cc == 1 {
            self.push(bus, Long, self.pc)?;
        }
        self.pc = base.wrapping_add(disp);
        Ok(())
    }

    fn binary(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        let group = op >> 12;
        let reverse = op & 0x100 != 0;
        if op & 0xc0 == 0xc0 {
            return self.address_or_product(bus, op, x);
        }
        let size = Size::decode(op);
        if reverse && op & 63 < 16 && (group != 11 || op & 8 != 0) {
            return self.pair(bus, op, x, size);
        }
        let ea = self.ea(bus, op, size);
        let (src, dest) = if reverse {
            (self.r[x] & size.mask(), ea)
        } else {
            (self.load(bus, ea, size)?, Ea::Reg(x))
        };
        let dst = self.load(bus, dest, size)?;
        let result = match group {
            8 => self.logic(size, dst | src),
            9 => self.arithmetic(Sub, size, dst, src),
            11 if reverse => self.logic(size, dst ^ src),
            11 => {
                self.arithmetic(Compare, size, dst, src);
                return Ok(());
            }
            12 => self.logic(size, dst & src),
            _ => self.arithmetic(Add, size, dst, src),
        };
        self.store(bus, dest, size, result)
    }

    fn address_or_product(&mut self, bus: &mut impl Bus, op: u16, x: usize) -> Exec {
        let group = op >> 12;
        let high = op & 0x100 != 0;
        if group == 8 || group == 12 {
            let src = self.source(bus, op, Word)?;
            if group == 8 {
                return self.divide(x, src, high);
            }
            self.multiply(x, src, high);
        } else {
            let size = if high { Long } else { Word };
            let src = size.extend(self.source(bus, op, size)?);
            let dst = self.r[x + 8];
            match group {
                9 => self.r[x + 8] = dst.wrapping_sub(src),
                11 => {
                    self.arithmetic(Compare, Long, dst, src);
                }
                _ => self.r[x + 8] = dst.wrapping_add(src),
            }
        }
        Ok(())
    }

    // Register pairs, predecrement pairs and CMPM's postincrement pair.
    fn pair(&mut self, bus: &mut impl Bus, op: u16, x: usize, size: Size) -> Exec {
        let group = op >> 12;
        let y = usize::from(op & 7);
        if group == 12 && size != Byte {
            match op & 0xf8 {
                0x40 => self.r.swap(x, y),
                0x48 => self.r.swap(x + 8, y + 8),
                _ => self.r.swap(x, y + 8),
            }
            return Ok(());
        }
        let mode = if group == 11 {
            24
        } else if op & 8 != 0 {
            32
        } else {
            0
        };
        let src = self.source(bus, mode | y as u16, size)?;
        let ea = self.ea(bus, mode | x as u16, size);
        let dst = self.load(bus, ea, size)?;
        let result = match group {
            8 | 12 => self.decimal(group == 12, dst, src),
            11 => {
                self.arithmetic(Compare, size, dst, src);
                return Ok(());
            }
            _ => self.arithmetic(if group == 9 { SubX } else { AddX }, size, dst, src),
        };
        self.store(bus, ea, size, result)
    }
}
