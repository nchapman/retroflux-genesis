//! Boards for the 8-bit consoles, from Genesis Plus GX 51348f6
//! core/cart_hw/sms_cart.c. See NOTICE-Genesis-Plus-GX.md.
use crate::{catalog::Expansion, catalog::Kit};
use board::{Block, Paging};

mod board;
mod tablet;
pub(crate) use board::Board;
pub(crate) use tablet::Tablet;

// GX 51348f6 core/cart_hw/sms_cart.c selects Codemasters via a board
// database. Identify the board from its extended header instead: page
// count and a little-endian word sum paired with its additive inverse.
fn codemasters_header(rom: &[u8]) -> bool {
    let Some(header) = rom.get(0x7fe0..0x8000) else {
        return false;
    };
    let expected = u16::from_le_bytes([header[6], header[7]]);
    let inverse = u16::from_le_bytes([header[8], header[9]]);
    if rom.len() <= 0xc000
        || usize::from(header[0]) * 0x4000 != rom.len()
        || &header[16..24] != b"TMR SEGA"
        || expected.wrapping_add(inverse) != 0
    {
        return false;
    }
    rom[..0x7ff0]
        .as_chunks::<2>()
        .0
        .iter()
        .chain(rom[0x8000..].as_chunks::<2>().0)
        .fold(0u16, |sum, &pair| {
            sum.wrapping_add(u16::from_le_bytes(pair))
        })
        == expected
}

/// Sega 16 KiB mapper. The page increment takes effect on a bank write;
/// changing control alone only remaps the two upper windows.
pub(crate) struct Sega8 {
    pub codemasters: bool,
    pub serial: Option<crate::microwire::Microwire>,
    special: Option<Board>,
    /// Whether writes concern `special` or `tablet`.
    rare: bool,
    pub tablet: Option<Tablet>,
    /// Whether the control register moves pages, as on Sega's boards.
    page_offset: bool,
    rom: Box<[u8]>,
    pub registers: [u8; 4],
    pub pages: [u8; 3],
    pub ram: Box<[u8]>,
    ram_mask: usize,
    /// RAM on an SG-1000 cartridge or adapter, and the window it answers in.
    pub extra: Box<[u8]>,
    window: std::ops::Range<usize>,
    pub save: Box<[u8]>,
    /// ROM offset behind each kilobyte below $C000, or `SLOW`. Derived from
    /// the registers, since most of a frame's reads come through here.
    map: [u32; 48],
}

/// Something other than ROM may answer here. Past the end of any ROM, yet small
/// enough that adding to it can't wrap a 32-bit index.
const SLOW: u32 = 1 << 31;

impl Sega8 {
    pub fn new(rom: &[u8], kit: impl Into<Kit>) -> Self {
        let Kit {
            model,
            expansion,
            board: special,
            ..
        } = kit.into();
        let ordinary = special.is_none() && rom.len() > 0xc000;
        let page_offset = special != Some(Board::SegaPlain);
        let mut ram = vec![0; 8192].into_boxed_slice();
        if model.is_master() {
            ram[0] = 0xa8;
        }
        let (window, extra) = match expansion {
            None => (0..0, 0),
            Some(Expansion::Small) => (0x8000..0xc000, 0x800),
            Some(Expansion::Large) => (0x8000..0xc000, 0x2000),
            Some(Expansion::Low) => (0x2000..0x4000, 0x2000),
        };
        let mut board = Self {
            codemasters: ordinary && codemasters_header(rom),
            serial: (model.is_gear() && ordinary && crate::microwire::installed(rom))
                .then_some(crate::microwire::Microwire::NEW),
            special: special.filter(|board| board.special()),
            page_offset,
            rare: special.is_some_and(|board| !board.is_sega()),
            tablet: (special == Some(Board::Terebi)).then(Tablet::new),
            rom: rom.into(),
            registers: [0; 4],
            pages: [0; 3],
            ram,
            ram_mask: model.work_ram() - 1,
            extra: vec![0; extra].into_boxed_slice(),
            window,
            save: vec![
                0xff;
                if ordinary || special.is_some_and(Board::has_ram) {
                    32768
                } else {
                    0
                }
            ]
            .into_boxed_slice(),
            map: [SLOW; 48],
        };
        board.reset_paging();
        board
    }

    pub fn reset_paging(&mut self) {
        if let Some(board) = self.special {
            self.set_paging(board.power_on());
            return;
        }
        let last = if self.codemasters || self.serial.is_some() {
            0
        } else {
            2
        };
        self.registers = [0, 0, 1, last];
        self.pages = [0, 1, last];
        self.map_all();
    }

    /// Whether the registers never change.
    pub fn unpaged(&self) -> bool {
        self.special.is_none() && self.save.is_empty()
    }

    fn paging(&self) -> Paging {
        Paging {
            registers: self.registers,
            over_ram: self.pages[0] != 0,
        }
    }

    fn set_paging(&mut self, paging: Paging) {
        self.registers = paging.registers;
        self.pages = [paging.over_ram.into(), 0, 0];
        self.map_all();
    }

    pub fn special_board(&self) -> bool {
        self.special.is_some()
    }

    /// What a special board has at an address below $C000.
    fn block(&self, board: Board, addr: usize) -> Block {
        board.block(self.paging(), self.rom.len().div_ceil(1024), addr >> 10)
    }

    /// Follow a change to any register, including a restored one.
    pub fn map_all(&mut self) {
        if let Some(board) = self.special {
            for i in 0..48 {
                self.map[i] = match self.block(board, i << 10) {
                    Block::Rom(block) => (block << 10) as u32,
                    _ => SLOW,
                };
            }
            return;
        }
        for window in 0..3 {
            self.map_window(window);
        }
    }

    fn map_window(&mut self, window: usize) {
        let start = window * 16;
        if self.save.is_empty() {
            for block in start..start + 16 {
                let addr = block << 10;
                let measured = self.tablet.is_some() && matches!(addr, 0x8000 | 0xa000);
                self.map[block] = if measured || self.window.contains(&addr) {
                    SLOW
                } else {
                    self.rom_offset(addr) as u32
                };
            }
            return;
        }
        let base = self.rom_offset((window << 14) | 0x400) - 0x400;
        for (i, entry) in self.map[start..start + 16].iter_mut().enumerate() {
            *entry = (base + (i << 10)) as u32;
        }
        match window {
            // The vectors stay put on Sega's own boards.
            0 if !self.codemasters => self.map[0] = 0,
            2 => {
                for block in 32..48 {
                    if self.save_offset(block << 10).is_some() {
                        self.map[block] = SLOW;
                    }
                }
                if self.serial.is_some() {
                    self.map[32] = SLOW;
                }
            }
            _ => (),
        }
    }

    fn save_offset(&self, addr: usize) -> Option<usize> {
        if self.codemasters {
            return ((0xa000..0xc000).contains(&addr) && self.registers[2] & 0x80 != 0)
                .then_some(addr & 0x3fff);
        }
        if self
            .special
            .is_some_and(|board| board != Board::Korea16kRam)
        {
            return None;
        }
        let ctrl = self.registers[0];
        match addr {
            0x8000..=0xbfff if ctrl & 8 != 0 => {
                Some((addr & 0x3fff) | (usize::from(ctrl & 4) << 12))
            }
            0xc000.. if ctrl & 16 != 0 => Some(addr & 0x3fff),
            _ => None,
        }
    }

    #[inline]
    pub fn read(&self, address: u16) -> u8 {
        let addr = usize::from(address);
        // Work RAM, unless a mapper that can has put a save over it.
        if addr >= 0xc000 && self.registers[0] & 16 == 0 {
            return self.ram[addr & self.ram_mask];
        }
        if let Some(&base) = self.map.get(addr >> 10)
            && let Some(&byte) = self.rom.get(base as usize + (addr & 1023))
        {
            return byte;
        }
        self.read_slow(address)
    }

    /// Whether every write can reach more than a byte of memory.
    pub fn rare(&self) -> bool {
        self.rare
    }

    #[inline(never)]
    fn read_slow(&self, address: u16) -> u8 {
        if address == 0x8000
            && let Some(chip) = self.serial
            && chip.enabled
        {
            return chip.read();
        }
        if let Some(tablet) = &self.tablet
            && let 0x8000 | 0xa000 = address
        {
            return tablet.read(address == 0xa000);
        }
        let addr = usize::from(address);
        if let Some(board) = self.special
            && addr < 0xc000
        {
            match self.block(board, addr) {
                Block::Reversed(block) => {
                    let byte = self.rom.get(block << 10 | addr & 1023);
                    return byte.map_or(0xff, |byte| byte.reverse_bits());
                }
                Block::Ram => (),
                _ => return 0xff,
            }
        }
        if let Some(i) = self.save_offset(addr) {
            return self.save[i];
        }
        if addr >= 0xc000 {
            return self.ram[addr & self.ram_mask];
        }
        // Only boards without a mapper have other RAM, so test for it there.
        if self.save.is_empty() && self.window.contains(&addr) {
            return self.extra[self.extra_offset(addr)];
        }
        self.rom.get(self.rom_offset(addr)).copied().unwrap_or(0xff)
    }

    fn extra_offset(&self, addr: usize) -> usize {
        addr & (self.extra.len() - 1)
    }

    fn rom_offset(&self, addr: usize) -> usize {
        if let Some(board) = self.special {
            return match self.block(board, addr) {
                Block::Rom(block) | Block::Reversed(block) => block << 10 | addr & 1023,
                _ => self.rom.len(),
            };
        }
        match addr {
            0..1024 if !self.codemasters => addr,
            // Boards without a mapper decode $8000 separately, and leave it
            // open when there is nothing to put there.
            0..0x8000 if self.save.is_empty() => addr % self.rom.len().max(1),
            _ if self.save.is_empty() => match self.rom.len().saturating_sub(0x8000) {
                0 => addr.max(self.rom.len()),
                upper => 0x8000 + addr % upper,
            },
            _ => {
                let page = usize::from(self.pages[addr >> 14]) % self.rom.len().div_ceil(16384);
                page * 16384 + (addr & 16383)
            }
        }
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, address: u16) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        if address == 0x8000 && self.serial.is_some_and(|chip| chip.enabled) {
            return location("microwire", 0);
        }
        let addr = usize::from(address);
        if let Some(i) = self.save_offset(addr) {
            location("save", i)
        } else if addr >= 0xc000 {
            location("system", addr & self.ram_mask)
        } else if self.window.contains(&addr) {
            location("cartridge-ram", self.extra_offset(addr))
        } else {
            location("rom", self.rom_offset(addr))
        }
    }

    #[cfg(test)]
    pub fn write(&mut self, address: u16, mut value: u8) {
        if let Some(cell) = self.write_cell(address, &mut value) {
            *cell = value;
        }
    }

    /// Follow a write to a special board or a tablet. Kept apart from the
    /// ordinary path, which every write to RAM takes.
    #[cold]
    #[inline(never)]
    fn write_rare(&mut self, address: u16, value: u8) -> Option<u8> {
        if let Some(tablet) = &mut self.tablet
            && address == 0x6000
        {
            tablet.write(value);
        }
        let Some(board) = self.special else {
            return Some(value);
        };
        let mut paging = self.paging();
        let kept = board.write(&mut paging, address, value);
        if paging != self.paging() {
            self.set_paging(paging);
        }
        kept
    }

    // Mapper writes take effect before selecting the backing byte, even
    // when the write itself changes the upper window at FFFC.
    // Some boards also change the value on its way to RAM.
    #[inline(always)]
    pub fn write_cell(&mut self, address: u16, stored: &mut u8) -> Option<&mut u8> {
        let addr = usize::from(address);
        let value = *stored;
        if self.rare {
            *stored = self.write_rare(address, value)?;
        } else if let Some(chip) = &mut self.serial {
            match addr {
                0xfffc => chip.control(value),
                0x8000 if chip.enabled => {
                    chip.drive(value, &mut self.save);
                    return None;
                }
                0xfffd..=0xffff => {
                    let window = addr - 0xfffd;
                    self.registers[window + 1] = value;
                    self.pages[window] = value;
                    self.map_window(window);
                }
                _ => {}
            }
        } else if self.codemasters {
            if matches!(addr, 0 | 0x4000 | 0x8000) {
                let window = addr >> 14;
                self.registers[window + 1] = value;
                self.pages[window] = value;
                self.map_window(window);
                self.map_window(2);
            }
        } else if addr >= 0xfffc && !self.save.is_empty() {
            let reg = addr & 3;
            self.registers[reg] = value;
            let window = if reg == 0 { 2 } else { reg - 1 };
            let increment = if self.page_offset {
                ((4 - (self.registers[0] & 3)) & 3) * 8
            } else {
                0
            };
            self.pages[window] = ((usize::from(self.registers[window + 1])
                + usize::from(increment))
                % self.rom.len().div_ceil(16384)) as u8;
            self.map_window(window);
        }
        if let Some(i) = self.save_offset(addr) {
            Some(&mut self.save[i])
        } else if addr >= 0xc000 {
            Some(&mut self.ram[addr & self.ram_mask])
        } else if self.save.is_empty() && self.window.contains(&addr) {
            Some(&mut self.extra[self.extra_offset(addr)])
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Model;

    #[test]
    fn microwire_uses_serial_io_instead_of_parallel_ram() {
        let mut board = Sega8::new(&vec![0x55; 65536], Model::Gear);
        board.serial = Some(crate::microwire::Microwire::NEW);
        board.reset_paging();
        board.write(0xfffc, 8);
        assert_eq!(board.read(0x8000), 3);
        assert_eq!(board.read(0x8001), 0x55);
        board.write(0x8000, 4);
        assert_eq!(board.read(0x8000), 7);
        board.write(0xfffc, 0x88);
        assert_eq!(board.read(0x8000), 0x55);
    }

    fn codemasters_rom() -> Vec<u8> {
        let mut rom: Vec<_> = (0..65536).map(|i| (i >> 14) as u8).collect();
        rom[0x7fe0..0x7ff0].fill(0);
        rom[0x7fe0] = 4;
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        let sum = rom[..0x7ff0]
            .iter()
            .chain(&rom[0x8000..])
            .enumerate()
            .fold(0u16, |acc, (i, &v)| {
                acc.wrapping_add(u16::from(v) << (8 * (i % 2)))
            });
        rom[0x7fe6..0x7fe8].copy_from_slice(&sum.to_le_bytes());
        rom[0x7fe8..0x7fea].copy_from_slice(&sum.wrapping_neg().to_le_bytes());
        rom
    }

    #[test]
    fn invalid_codemasters_checksum_keeps_sega_paging() {
        let mut rom = codemasters_rom();
        rom[0x9000] ^= 1;
        let board = Sega8::new(&rom, Model::Sms);
        assert_eq!(board.read(0x8000), 2);
    }

    #[test]
    fn codemasters_pages_include_vectors_and_leave_work_ram_alone() {
        let mut board = Sega8::new(&codemasters_rom(), Model::Gear);
        assert_eq!(board.read(0x8000), 0);
        board.write(0, 3);
        board.write(0xfffd, 2);
        assert_eq!((board.read(0), board.read(0xdffd)), (3, 2));
        board.write(0x4000, 2);
        board.write(0x8000, 5);
        board.write(0x8001, 0);
        assert_eq!((board.read(0x4000), board.read(0x8000)), (2, 1));
        board.reset_paging();
        assert_eq!(board.pages, [0, 1, 0]);
    }

    #[test]
    fn codemasters_ram_overlays_only_the_upper_half_of_bank_two() {
        let mut board = Sega8::new(&codemasters_rom(), Model::Sms);
        board.write(0x4000, 0x81);
        board.write(0xa000, 42);
        board.write(0x8000, 3);
        assert_eq!((board.read(0x9fff), board.read(0xa000)), (3, 42));
        board.write(0x4000, 1);
        assert_eq!(board.read(0xa000), 3);
        board.write(0x4000, 0x80);
        assert_eq!(board.read(0xa000), 42);
    }

    #[test]
    fn switching_banks_preserves_vectors_ram_and_both_save_pages() {
        let rom: Vec<_> = (0..65536).map(|i| (i >> 14) as u8).collect();
        let mut board = Sega8::new(&rom, Model::Sms);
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
    fn small_cartridges_leave_the_third_window_open() {
        let mut rom: Vec<_> = (0..40).flat_map(|page| [page; 1024]).collect();
        let board = Sega8::new(&rom[..0x4000], Model::Sg);
        assert_eq!((board.read(0x4400), board.read(0x8000)), (1, 0xff));
        let board = Sega8::new(&rom, Model::Sg);
        assert_eq!((board.read(0x8400), board.read(0xa400)), (33, 33));
        rom.truncate(0x400);
        assert_eq!(Sega8::new(&rom, Model::Sg).read(0xbfff), 0xff);
    }

    #[test]
    fn sg_1000_work_ram_repeats_at_its_installed_size() {
        for (model, size) in [
            (Model::Sg, 0x400),
            (Model::SgTwo, 0x800),
            (Model::SgExpanded, 0x2000),
        ] {
            let mut board = Sega8::new(&[0; 0x8000], model);
            assert_eq!(board.read(0xc000), 0);
            board.write(0xc000, 1);
            board.write(0xc000 + size / 2, 2);
            assert_eq!(board.read(0xc000 + size), 1);
            assert_eq!(board.read(0xffff - size / 2 + 1), 2);
        }
    }

    #[test]
    fn cartridge_ram_answers_in_its_own_window() {
        for (expansion, at, size) in [
            (Expansion::Small, 0x8000, 0x800),
            (Expansion::Large, 0x8000, 0x2000),
            (Expansion::Low, 0x2000, 0x2000),
        ] {
            let mut board = Sega8::new(
                &[7; 0x8000],
                Kit {
                    expansion: Some(expansion),
                    ..Model::Sg.into()
                },
            );
            assert_eq!(board.read(at), 0);
            board.write(at, 5);
            board.write(at - 1, 6);
            assert_eq!((board.read(at), board.read(at - 1)), (5, 7));
            if at == 0x8000 {
                assert_eq!(board.read(at + size), 5);
            } else {
                assert_eq!(board.read(at + size), 7);
            }
        }
    }
}
