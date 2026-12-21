//! Operand resolution. Side effects happen once, including for read-modify-write.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Size {
    Byte = 1,
    Word = 2,
    Long = 4,
}

impl Size {
    pub(super) fn decode(width: u8) -> Self {
        match width {
            0 => Byte,
            1 => Word,
            2 => Long,
            _ => unreachable!("reserved operand size"),
        }
    }

    pub(super) fn mask(self) -> u32 {
        match self {
            Byte => 0xff,
            Word => 0xffff,
            Long => u32::MAX,
        }
    }

    pub(super) fn sign(self) -> u32 {
        1 << (8 * self as u32 - 1)
    }

    pub(super) fn extend(self, value: u32) -> u32 {
        match self {
            Byte => value as i8 as u32,
            Word => value as i16 as u32,
            Long => value,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Ea {
    Reg(usize),
    Mem(u32),
    Immediate(u32),
}

impl M68k {
    pub(super) fn fetch(&mut self, bus: &mut impl Bus) -> u16 {
        // GX enables prefetch but disables address traps for program fetches.
        let value = if self.pc == self.pref_addr {
            self.pref_word
        } else {
            bus.read16(self.ticks, self.pc & 0xff_fffe)
        };
        self.pc = self.pc.wrapping_add(2);
        self.pref_addr = self.pc;
        self.pref_word = bus.read16(self.ticks, self.pc & 0xff_fffe);
        value
    }

    pub(super) fn immediate(&mut self, bus: &mut impl Bus, size: Size) -> u32 {
        let first = u32::from(self.fetch(bus));
        if size == Long {
            first << 16 | u32::from(self.fetch(bus))
        } else {
            first & size.mask()
        }
    }

    pub(super) fn read(&self, bus: &mut impl Bus, addr: u32, size: Size) -> Exec<u32> {
        if size == Byte {
            return Ok(bus.read8(self.ticks, addr & ADDRESS).into());
        }
        if addr & 1 != 0 {
            return Err(Fault::Address(addr, true));
        }
        let first = u32::from(bus.read16(self.ticks, addr & ADDRESS));
        Ok(if size == Long {
            first << 16 | u32::from(bus.read16(self.ticks, addr.wrapping_add(2) & ADDRESS))
        } else {
            first
        })
    }

    pub(super) fn write(&self, bus: &mut impl Bus, addr: u32, size: Size, value: u32) -> Exec {
        if size == Byte {
            bus.write8(self.ticks, addr & ADDRESS, value as u8);
            return Ok(());
        }
        if addr & 1 != 0 {
            return Err(Fault::Address(addr, false));
        }
        let mut addr = addr & ADDRESS;
        if size == Long {
            bus.write16(self.ticks, addr, (value >> 16) as u16);
            addr = (addr + 2) & ADDRESS;
        }
        bus.write16(self.ticks, addr, value as u16);
        Ok(())
    }

    pub(super) fn write_reverse(&self, bus: &mut impl Bus, addr: u32, value: u32) -> Exec {
        self.write(bus, addr.wrapping_add(2), Word, value)?;
        self.write(bus, addr, Word, value >> 16)
    }

    pub(super) fn push(&mut self, bus: &mut impl Bus, size: Size, value: u32) -> Exec {
        self.r[SP] = self.r[SP].wrapping_sub(size as u32);
        self.write(bus, self.r[SP], size, value)
    }

    pub(super) fn pop(&mut self, bus: &mut impl Bus, size: Size) -> Exec<u32> {
        let addr = self.r[SP];
        self.r[SP] = addr.wrapping_add(size as u32);
        self.read(bus, addr, size)
    }

    fn indexed(&mut self, bus: &mut impl Bus, base: u32) -> u32 {
        let ext = self.fetch(bus);
        let index = self.r[(ext >> 12) as usize];
        let offset = if ext & 0x800 == 0 {
            Word.extend(index)
        } else {
            index
        };
        base.wrapping_add(offset).wrapping_add(ext as i8 as u32)
    }

    pub(super) fn address(&mut self, bus: &mut impl Bus, code: u16, size: Size) -> u32 {
        let reg = 8 + (code & 7) as usize;
        let base = self.r[reg];
        let delta = if reg == SP && size == Byte {
            2
        } else {
            size as u32
        };
        match code & 63 {
            16..=23 => base,
            24..=31 => {
                self.r[reg] = base.wrapping_add(delta);
                base
            }
            32..=39 => {
                self.r[reg] = base.wrapping_sub(delta);
                self.r[reg]
            }
            40..=47 => base.wrapping_add(self.fetch(bus) as i16 as u32),
            48..=55 => self.indexed(bus, base),
            56 => self.fetch(bus) as i16 as u32,
            57 => self.immediate(bus, Long),
            58 => self.pc.wrapping_add(self.fetch(bus) as i16 as u32),
            59 => self.indexed(bus, self.pc),
            _ => unreachable!("invalid control mode"),
        }
    }

    pub(super) fn ea(&mut self, bus: &mut impl Bus, code: u16, size: Size) -> Ea {
        match code & 63 {
            r @ 0..=15 => Ea::Reg(r as usize),
            60 => Ea::Immediate(self.immediate(bus, size)),
            mode => {
                let mut addr = self.address(bus, mode, size);
                // PC-relative operands use the program path in GX.
                if mode >= 58 && size != Byte {
                    addr &= !1;
                }
                Ea::Mem(addr)
            }
        }
    }

    pub(super) fn load(&self, bus: &mut impl Bus, ea: Ea, size: Size) -> Exec<u32> {
        match ea {
            Ea::Reg(r) => Ok(self.r[r] & size.mask()),
            Ea::Mem(addr) => self.read(bus, addr, size),
            Ea::Immediate(v) => Ok(v),
        }
    }

    pub(super) fn source(&mut self, bus: &mut impl Bus, code: u16, size: Size) -> Exec<u32> {
        let ea = self.ea(bus, code, size);
        self.load(bus, ea, size)
    }

    pub(super) fn put(&mut self, r: usize, size: Size, value: u32) {
        self.r[r] = (self.r[r] & !size.mask()) | (value & size.mask());
    }

    pub(super) fn store(&mut self, bus: &mut impl Bus, ea: Ea, size: Size, value: u32) -> Exec {
        match ea {
            Ea::Reg(r) => {
                self.put(r, size, value);
                Ok(())
            }
            Ea::Mem(addr) => self.write(bus, addr, size, value),
            Ea::Immediate(_) => unreachable!("write to immediate"),
        }
    }
}
