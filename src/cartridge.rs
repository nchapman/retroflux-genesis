//! Cartridge headers and physical board wiring. See NOTICE-Genesis-Plus-GX.md.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum System {
    Sms,
    Gear,
    Genesis,
}

impl System {
    pub fn resolve(rom: &[u8], requested: &str) -> Result<Self, &'static str> {
        let md = rom
            .get(0x100..0x110)
            .is_some_and(|s| s.trim_ascii_start().starts_with(b"SEGA"));
        let header = [0x2000, 0x4000, 0x8000]
            .into_iter()
            .filter_map(|end| rom.get(end - 16..end))
            .find(|h| h.starts_with(b"TMR SEGA"));
        let system = match requested {
            "sms" => Self::Sms,
            "gg" => Self::Gear,
            "genesis" => Self::Genesis,
            "auto" => match (md, header.map(|h| h[15] >> 4)) {
                (true, None) => Self::Genesis,
                (false, Some(3 | 4)) => Self::Sms,
                (false, Some(5..=7)) => Self::Gear,
                _ => return Err("ambiguous or missing Sega header; select the cartridge system"),
            },
            _ => return Err("unknown Sega system"),
        };
        match system {
            Self::Genesis
                if !(512..=0x400000).contains(&rom.len()) || !rom.len().is_multiple_of(2) =>
            {
                Err("invalid linear Genesis cartridge length")
            }
            Self::Sms | Self::Gear
                if !(0x2000..=0x400000).contains(&rom.len())
                    || !rom.len().is_multiple_of(0x2000) =>
            {
                Err("invalid 8-bit cartridge length")
            }
            _ => Ok(system),
        }
    }
}

/// Sega 16 KiB mapper. The page increment takes effect on a bank write;
/// changing control alone only remaps the two upper windows.
pub(crate) struct Sega8 {
    rom: Box<[u8]>,
    pub registers: [u8; 4],
    pub pages: [u8; 3],
    pub ram: Box<[u8]>,
    pub save: Box<[u8]>,
}

impl Sega8 {
    pub fn new(rom: &[u8], gear: bool) -> Self {
        let mut ram = vec![0; 8192].into_boxed_slice();
        if !gear {
            ram[0] = 0xa8;
        }
        Self {
            rom: rom.into(),
            registers: [0, 0, 1, 2],
            pages: [0, 1, 2],
            ram,
            save: vec![0xff; if rom.len() > 0xc000 { 32768 } else { 0 }].into_boxed_slice(),
        }
    }

    fn save_offset(&self, addr: usize) -> Option<usize> {
        let ctrl = self.registers[0];
        match addr {
            0x8000..=0xbfff if ctrl & 8 != 0 => {
                Some((addr & 0x3fff) | (usize::from(ctrl & 4) << 12))
            }
            0xc000.. if ctrl & 16 != 0 => Some(addr & 0x3fff),
            _ => None,
        }
    }

    pub fn read(&self, address: u16) -> u8 {
        let addr = usize::from(address);
        if let Some(i) = self.save_offset(addr) {
            return self.save[i];
        }
        if addr >= 0xc000 {
            return self.ram[addr & 8191];
        }
        self.rom.get(self.rom_offset(addr)).copied().unwrap_or(0xff)
    }

    fn rom_offset(&self, addr: usize) -> usize {
        match addr {
            0..1024 => addr,
            _ if self.save.is_empty() => addr % self.rom.len(),
            _ => {
                let page = usize::from(self.pages[addr >> 14]) % self.rom.len().div_ceil(16384);
                page * 16384 + (addr & 16383)
            }
        }
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, address: u16) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        let addr = usize::from(address);
        if let Some(i) = self.save_offset(addr) {
            location("save", i)
        } else if addr >= 0xc000 {
            location("system", addr & 8191)
        } else {
            location("rom", self.rom_offset(addr))
        }
    }

    #[cfg(test)]
    pub fn write(&mut self, address: u16, value: u8) {
        if let Some(cell) = self.write_cell(address, value) {
            *cell = value;
        }
    }

    // Mapper writes take effect before selecting the backing byte, even
    // when the write itself changes the upper window at FFFC.
    pub fn write_cell(&mut self, address: u16, value: u8) -> Option<&mut u8> {
        let addr = usize::from(address);
        if addr >= 0xfffc && !self.save.is_empty() {
            let reg = addr & 3;
            self.registers[reg] = value;
            let window = if reg == 0 { 2 } else { reg - 1 };
            let increment = ((4 - (self.registers[0] & 3)) & 3) * 8;
            self.pages[window] = ((usize::from(self.registers[window + 1])
                + usize::from(increment))
                % self.rom.len().div_ceil(16384)) as u8;
        }
        if let Some(i) = self.save_offset(addr) {
            Some(&mut self.save[i])
        } else if addr >= 0xc000 {
            Some(&mut self.ram[addr & 8191])
        } else {
            None
        }
    }
}

/// Linear Genesis board with optional parallel backup RAM. A single byte
/// lane has half as many physical cells as the address span.
pub(crate) struct Linear {
    rom: Box<[u8]>,
    start: u32,
    end: u32,
    shift: u32,
    pub control: u8,
    pub save: Box<[u8]>,
}

impl Linear {
    pub fn new(rom: &[u8]) -> Self {
        let address = |i: usize| u32::from_be_bytes([0, rom[i + 1], rom[i + 2], rom[i + 3]]);
        let (start, end) = (address(0x1b4), address(0x1b8));
        let shift = u32::from(start & 1 == end & 1);
        let size = if &rom[0x1b0..0x1b2] == b"RA"
            && start <= end
            && end < 0x800000
            && end - start < 65536
            && rom[0x1b2] & 0x18 != 8
        {
            ((end - start) >> shift) + 1
        } else {
            0
        };
        Self {
            rom: rom.into(),
            start,
            end,
            shift,
            control: u8::from(start as usize >= rom.len()),
            save: vec![0xff; size as usize].into_boxed_slice(),
        }
    }

    fn cell(&self, addr: u32) -> Option<usize> {
        if self.control & 1 == 0 || self.save.is_empty() || !(self.start..=self.end).contains(&addr)
        {
            return None;
        }
        let offset = addr - self.start;
        (offset & self.shift == 0).then_some((offset >> self.shift) as usize)
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, addr: u32) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        if let Some(i) = self.cell(addr) {
            location("save", i)
        } else {
            location("rom", self.rom_offset(addr))
        }
    }
    fn rom_offset(&self, addr: u32) -> usize {
        addr as usize & (self.rom.len().next_power_of_two() - 1)
    }

    pub fn read(&self, addr: u32) -> u8 {
        if let Some(i) = self.cell(addr) {
            return self.save[i];
        }
        let i = self.rom_offset(addr);
        self.rom.get(i).copied().unwrap_or(0xff)
    }

    #[cfg(test)]
    pub fn write(&mut self, addr: u32, value: u8) {
        if let Some(cell) = self.write_cell(addr) {
            *cell = value;
        }
    }
    pub fn write_cell(&mut self, addr: u32) -> Option<&mut u8> {
        if self.control & 2 != 0 {
            return None;
        }
        let i = self.cell(addr)?;
        Some(&mut self.save[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_is_bounded_and_ambiguity_requires_explicit_selection() {
        let mut rom = vec![0; 32768];
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[0x7fff] = 0x60;
        assert!(System::resolve(&rom[..32767], "auto").is_err());
        assert_eq!(System::resolve(&rom, "auto"), Ok(System::Gear));
        rom[256..260].copy_from_slice(b"SEGA");
        assert!(System::resolve(&rom, "auto").is_err());
        assert_eq!(System::resolve(&rom, "sms"), Ok(System::Sms));
    }
    #[test]
    fn switching_banks_preserves_vectors_ram_and_both_save_pages() {
        let rom: Vec<_> = (0..65536).map(|i| (i >> 14) as u8).collect();
        let mut board = Sega8::new(&rom, false);
        board.write(0xfffd, 3);
        assert_eq!(
            (board.read(1023), board.read(1024), board.read(0xdffd)),
            (0, 3, 3)
        );
        board.write(0xfffc, 8);
        board.write(0x8000, 12);
        board.write(0xfffc, 12);
        board.write(0x8000, 34);
        board.write(0xffff, 1);
        assert_eq!(board.read(0x8000), 34);
        board.write(0xfffc, 8);
        assert_eq!(board.read(0x8000), 12);
        board.write(0xfffc, 0);
        assert_eq!(board.read(0x8000), 1);
    }
    #[test]
    fn serial_eeprom_header_does_not_allocate_parallel_sram() {
        let mut rom = vec![0; 512];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\0\x20\0\x01\0\x20\0\x01");
        assert!(Linear::new(&rom).save.is_empty());
    }

    #[test]
    fn odd_lane_sram_respects_write_protection() {
        let mut rom = vec![0; 512];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\0\x07");
        let mut cart = Linear::new(&rom);
        cart.write(0x200002, 12);
        cart.write(0x200003, 34);
        cart.control = 3;
        cart.write(0x200003, 56);
        assert_eq!(cart.read(0x200003), 34);
        assert_eq!(&*cart.save, &[255, 34, 255, 255]);
    }
}
