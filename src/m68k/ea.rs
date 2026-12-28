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

    fn stride(self, reg: usize) -> u32 {
        if reg == SP && self == Byte {
            2
        } else {
            self as u32
        }
    }

    /// GX uses the program path for PC-relative data, bypassing odd-address
    /// traps. Keep the unmodified address for control flow and MOVEM's tail.
    pub(super) fn data_address(self, code: u16, addr: u32) -> u32 {
        if matches!(code & 63, 58 | 59) && self != Byte {
            addr & !1
        } else {
            addr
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

/// A resolved operand captures its access width as well as its location.
/// Reusing it for writeback cannot repeat an extension fetch or update An.
#[derive(Clone, Copy)]
pub(super) enum Ea {
    Reg(usize, Size),
    Mem(u32, Size),
    Immediate(u32, Size),
}

impl Ea {
    pub(super) fn size(self) -> Size {
        match self {
            Self::Reg(_, size) | Self::Mem(_, size) | Self::Immediate(_, size) => size,
        }
    }
}

impl<const SUB: bool> Cpu<SUB> {
    #[inline(always)]
    pub(super) fn fetch(&mut self, bus: &mut impl Bus) -> u16 {
        if SUB {
            let pc = self.pc;
            self.pc = pc.wrapping_add(2);
            return bus.fetch16(self.ticks, pc & 0xff_fffe, pc);
        }
        // GX enables prefetch but disables address traps for program fetches.
        let value = if self.pc == self.pref_addr {
            self.pref_word
        } else {
            bus.fetch16(self.ticks, self.pc & 0xff_fffe, self.pc)
        };
        self.pc = self.pc.wrapping_add(2);
        self.pref_addr = self.pc;
        self.pref_word = bus.fetch16(self.ticks, self.pc & 0xff_fffe, self.pc);
        value
    }

    #[inline(always)]
    pub(super) fn immediate(&mut self, bus: &mut impl Bus, size: Size) -> u32 {
        let first = u32::from(self.fetch(bus));
        if size == Long {
            first << 16 | u32::from(self.fetch(bus))
        } else {
            first & size.mask()
        }
    }

    #[inline(always)]
    pub(super) fn read(&self, bus: &mut impl Bus, addr: u32, size: Size) -> Exec<u32> {
        if size == Byte {
            return Ok(bus.read8(self.ticks, addr & ADDRESS, self.pc).into());
        }
        if !SUB && addr & 1 != 0 {
            return Err(Fault::Address(addr, true));
        }
        let addr = addr & !1;
        let first = u32::from(bus.read16(self.ticks, addr & ADDRESS, self.pc));
        Ok(if size == Long {
            first << 16 | u32::from(bus.read16(self.ticks, addr.wrapping_add(2) & ADDRESS, self.pc))
        } else {
            first
        })
    }

    #[inline(always)]
    pub(super) fn write(&self, bus: &mut impl Bus, addr: u32, size: Size, value: u32) -> Exec {
        if size == Byte {
            bus.write8(self.ticks, addr & ADDRESS, value as u8);
            return Ok(());
        }
        if !SUB && addr & 1 != 0 {
            return Err(Fault::Address(addr, false));
        }
        let mut addr = addr & ADDRESS & !1;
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

    // Both updates commit before the data cycle, even if it traps.
    #[inline(always)]
    pub(super) fn predecrement(&mut self, reg: usize, size: Size) -> u32 {
        self.r[reg] = self.r[reg].wrapping_sub(size.stride(reg));
        self.r[reg]
    }

    #[inline(always)]
    pub(super) fn postincrement(&mut self, reg: usize, size: Size) -> u32 {
        let addr = self.r[reg];
        self.r[reg] = addr.wrapping_add(size.stride(reg));
        addr
    }

    pub(super) fn push(&mut self, bus: &mut impl Bus, size: Size, value: u32) -> Exec {
        let addr = self.predecrement(SP, size);
        self.write(bus, addr, size, value)
    }

    pub(super) fn pop(&mut self, bus: &mut impl Bus, size: Size) -> Exec<u32> {
        let addr = self.postincrement(SP, size);
        self.read(bus, addr, size)
    }

    #[retroflux_cpu::decoder(16)]
    fn indexed(&mut self, bus: &mut impl Bus, base: u32) -> u32 {
        let extension = self.fetch(bus);
        match extension {
            // No scale or full-format extension on the 68000.
            Brief("index:r4 long:bool ... disp:s8") => {
                let value = self.r[index];
                let offset = if long { value } else { Word.extend(value) };
                base.wrapping_add(offset).wrapping_add(disp)
            }
        }
    }

    pub(super) fn displaced(&mut self, bus: &mut impl Bus, base: u32) -> u32 {
        base.wrapping_add(self.fetch(bus) as i16 as u32)
    }

    /// Control modes produce an address, not an aligned data access. For
    /// PC-relative modes sample PC before consuming the extension word.
    #[retroflux_cpu::decoder(16)]
    pub(super) fn address(&mut self, bus: &mut impl Bus, code: u16) -> u32 {
        match code {
            Indirect(".......... 010 reg:r3") => self.r[8 + reg],
            Displaced(".......... 101 reg:r3") => self.displaced(bus, self.r[8 + reg]),
            Indexed(".......... 110 reg:r3") => self.indexed(bus, self.r[8 + reg]),
            AbsoluteShort(".......... 111 000") => self.fetch(bus) as i16 as u32,
            AbsoluteLong(".......... 111 001") => self.immediate(bus, Long),
            PcDisplaced(".......... 111 010") => self.displaced(bus, self.pc),
            PcIndexed(".......... 111 011") => self.indexed(bus, self.pc),
            _ => unreachable!("invalid control mode"),
        }
    }

    #[inline(always)]
    #[retroflux_cpu::decoder(16)]
    pub(super) fn ea(&mut self, bus: &mut impl Bus, code: u16, size: Size) -> Ea {
        match code {
            Direct(".......... 00 reg:r4") => Ea::Reg(reg, size),
            Postincrement(".......... 011 reg:r3") => {
                Ea::Mem(self.postincrement(8 + reg, size), size)
            }
            Predecrement(".......... 100 reg:r3") => {
                Ea::Mem(self.predecrement(8 + reg, size), size)
            }
            Immediate(".......... 111 100") => Ea::Immediate(self.immediate(bus, size), size),
            _ => {
                let addr = self.address(bus, code);
                Ea::Mem(size.data_address(code, addr), size)
            }
        }
    }

    #[inline(always)]
    pub(super) fn load(&self, bus: &mut impl Bus, ea: Ea) -> Exec<u32> {
        match ea {
            Ea::Reg(r, size) => Ok(self.r[r] & size.mask()),
            Ea::Mem(addr, size) => self.read(bus, addr, size),
            Ea::Immediate(v, _) => Ok(v),
        }
    }

    #[inline(always)]
    pub(super) fn source(&mut self, bus: &mut impl Bus, code: u16, size: Size) -> Exec<u32> {
        let ea = self.ea(bus, code, size);
        self.load(bus, ea)
    }

    #[inline(always)]
    pub(super) fn put(&mut self, r: usize, size: Size, value: u32) {
        self.r[r] = (self.r[r] & !size.mask()) | (value & size.mask());
    }

    #[inline(always)]
    pub(super) fn store(&mut self, bus: &mut impl Bus, ea: Ea, value: u32) -> Exec {
        match ea {
            Ea::Reg(r, size) => {
                self.put(r, size, value);
                Ok(())
            }
            Ea::Mem(addr, size) => self.write(bus, addr, size, value),
            Ea::Immediate(..) => unreachable!("write to immediate"),
        }
    }
}
