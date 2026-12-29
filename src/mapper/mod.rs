//! Genesis cartridges that switch pages or hold hardware of their own, from
//! Genesis Plus GX 51348f6 core/cart_hw/md_cart.c and sram.c.
//! Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
mod catalog;
mod flash;
mod spi;

use crate::cartridge::{SSF_SIZE, product, title, titled, word_sum};
use flash::{Command, Flash, Model};
use retroflux_state::{Error, Reader, Result, State, Writer};
use spi::Spi;

/// 64 KiB pages below $a00000, as many as the largest cartridge fills.
pub(crate) const PAGES: usize = 0xa0;
/// Pages below $400000, where the console selects the cartridge.
const SLOT: usize = 0x40;
/// Pages that hold no ROM.
const BLANK: u8 = PAGES as u8;
const BOOT: u8 = 0xfd;
const RAM: u8 = 0xfe;
const OPEN: u8 = 0xff;
/// The page that Sega's latch switches between ROM and RAM.
const LATCHED: usize = 0x20;
const RAM_BYTES: usize = 0x10000;

type Values = &'static [(u32, u8)];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Everything that Genesis Plus GX offers a cartridge it doesn't know:
    /// Sega's RAM latch, 512 KiB pages and multi-game cartridges.
    Usual,
    /// 512 KiB pages alone, perhaps all but the first.
    Paged {
        fixed_first: bool,
    },
    /// ROM through the whole cartridge area.
    Flat,
    /// Pages and a serial EEPROM.
    Serial,
    Sf001,
    Sf002,
    Sf004,
    Wd1601,
    Mario64,
    /// The game reads values that never change.
    Fixed(Values),
    /// The same, on the upper half of the bus.
    FixedHigh(Values),
    Halves(u8, u8),
    /// Four registers, perhaps with a page switch above them.
    Latches {
        paged: bool,
    },
    /// Switches pages, and perhaps rearranges the bits of a register.
    Scrambler {
        registers: bool,
    },
    /// Divides a register by two.
    Halver,
    /// Counts bits up and gives back one less.
    Adder,
    TopShooter,
    Realtec,
    Radica {
        wide: bool,
        resets: bool,
    },
    /// 1800 games in one.
    Menu,
    /// 250 games in one.
    Golden,
    /// ROM that can be unlocked and written.
    Writable,
}

impl Kind {
    /// The board that a header names.
    fn titled(rom: &[u8]) -> Option<Self> {
        let (console, domestic) = (&rom[0x100..0x110], title(rom, 0x120));
        let (maker, name) = (&rom[0x180..0x182], &rom[0x182..0x18e]);
        let sf = |id| maker == b"SF" && contains(name, id);
        // Copies of these games can name a page switch that they don't use.
        let usual = titled(rom, b"DEMONS OF ASTEBORG")
            || titled(rom, b"ASTEBROS")
            || contains(&domestic, b"DAEMON CLAW")
            || contains(&domestic, b"Real Bout Fatal Fury Genesis Lite");
        Some(if usual {
            Self::Usual
        } else if contains(console, b"SEGA SSF") {
            Self::Paged { fixed_first: false }
        } else if contains(&domestic, b"SUPER STREET FIGHTER2") {
            Self::Paged { fixed_first: true }
        } else if contains(name, b"T-5740") {
            Self::Serial
        } else if sf(b"001") {
            Self::Sf001
        } else if sf(b"002") {
            Self::Sf002
        } else if sf(b"004") {
            Self::Sf004
        } else if rom.len() == 0x400000 && &rom[0x200150..0x200155] == b"CANON" {
            Self::Wd1601
        } else if rom[8..12] == [0x60, 0, 1, 0xf6] && word_sum(&rom[0x200..]) == 0xf894 {
            Self::Mario64
        } else {
            return None;
        })
    }

    /// Whether the reset button puts the pages back.
    const fn resets(self) -> bool {
        matches!(
            self,
            Self::Paged { .. }
                | Self::Serial
                | Self::Wd1601
                | Self::Latches { paged: true }
                | Self::Scrambler { .. }
                | Self::Realtec
                | Self::Radica { resets: true, .. }
                | Self::Menu
                | Self::Golden
        )
    }
}

/// How much of the floating bus a read gets when no part answers it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Open {
    Bus,
    /// Registers on the low byte lane hold the high one at zero.
    Narrow,
    /// Registers that only answer words give bytes the low half.
    Wide,
}

/// What a cartridge answers to a read.
enum Reply {
    Memory,
    Nothing(Open),
    Value(u16),
}

/// The parts that a board connects to its pages.
pub(crate) struct Cells<'a> {
    pub rom: &'a mut [u8],
    pub ram: &'a mut [u8],
}

pub(crate) struct Mapper {
    kind: Kind,
    /// Whether Sega's latch has RAM to show.
    backed: bool,
    /// What each page shows, unless the RAM latch covers it.
    pages: [u8; PAGES],
    /// Whether RAM covers the latched page, and whether it is read-only.
    latch: u8,
    /// Whether the reset button restores the first pages.
    resets: bool,
    regs: [u8; 4],
    /// The last ROM page that the dump fills.
    size: usize,
    /// Pages whose writes reach the flash chip, besides the first.
    sectors: std::ops::Range<usize>,
    flash: Option<Flash>,
    spi: Option<Spi>,
}

const COVERED: u8 = 1;
const PROTECTED: u8 = 2;
/// What a game last chose for ROM that it can write.
const WRITABLE: u8 = 1;
const LOCKED: u8 = 2;

fn contains(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|window| window == part)
}

/// The first and last address of backup RAM, as GX reads it from the header.
/// None if there is none.
fn declared_ram(rom: &[u8], checksums: (u16, u16)) -> Option<(u32, u32)> {
    const DEFAULT: (u32, u32) = (0x200000, 0x20ffff);
    const ODD: (u32, u32) = (0x200001, 0x203fff);
    let address = |i: usize| u32::from_be_bytes([0, rom[i + 1], rom[i + 2], rom[i + 3]]);
    let (start, end) = (address(0x1b4), address(0x1b8));
    let (kind, name) = (&rom[0x180..0x182], &rom[0x182..0x18e]);
    let sf = |board| kind == b"SF" && contains(name, board);
    match &rom[0x1b0..0x1b2] {
        b"RA" if start == 0xff0000 => None,
        b"RA" if start >= 0x800000 => Some(DEFAULT),
        b"RA" if start > end || end - start >= 0x10000 => Some((start, start + 0xffff)),
        b"RA" | b"FL" => Some((start, end)),
        _ if matches!(checksums, (0x8104, 0xaeaa | 0x8dba)) => Some((0x400001, 0x40ffff)),
        _ if checksums == (0, 0x1f7f) => Some(ODD),
        _ if sf(b"001") && checksums.0 == 0x3e08 => Some((0x3c0001, 0x3cffff)),
        _ if sf(b"001") => Some((0x400001, 0x40ffff)),
        _ if sf(b"004") => Some(ODD),
        _ if titled(rom, b"SONIC & KNUCKLES") => (rom.len() == 0x400000).then_some(ODD),
        _ if titled(rom, b"COLOCODX") => Some((0x7e0000, 0x7fffff)),
        // GX: this game tests that nothing keeps what it writes.
        _ if contains(name, b"T-113016") || titled(rom, b"SONIC THE HEDGEHOG 2") => None,
        _ => (rom.len() <= 0x200000).then_some(DEFAULT),
    }
}

/// Whether a program names the page registers. One match could be chance.
fn switches_pages(rom: &[u8]) -> bool {
    rom.as_chunks::<2>()
        .0
        .windows(2)
        .filter(|long| {
            matches!(long, [[0, 0xa1], [0x30, register]] if *register >= 0xf3 && register & 1 != 0)
        })
        .take(2)
        .count()
        == 2
}

fn unusual_ram(rom: &[u8], checksums: (u16, u16)) -> bool {
    if matches!(checksums, (0x8104, 0xaeaa | 0x8dba)) {
        return true;
    }
    let address = |i: usize| u32::from_be_bytes([0, rom[i + 1], rom[i + 2], rom[i + 3]]);
    let (start, end) = (address(0x1b4), address(0x1b8));
    &rom[0x1b0..0x1b2] == b"RA"
        && product(rom) != b"T-26013"
        && start != 0xff0000
        && (start >= 0x800000
            || start > end
            || end - start >= 0x10000
            || (rom[0x1b2] & 0x18 == 8 && end - start > 2))
}

impl Mapper {
    /// The board of a cartridge that needs one, preparing the ROM for it.
    /// Also whether the board has RAM.
    /// Its program only counts if it `runs`.
    pub fn detect(rom: &mut Vec<u8>, runs: bool) -> Option<(Self, bool)> {
        let checksums = (
            u16::from_be_bytes([rom[0x18e], rom[0x18f]]),
            word_sum(&rom[0x200..]),
        );
        let ram = declared_ram(rom, checksums);
        let mut board = Self::new(rom.len());
        let known = catalog::BOARDS
            .iter()
            .find(|&&(header, sum, _)| (header, sum) == checksums);
        if let Some(&(_, _, kind)) = known {
            board.connect(kind);
        } else if let Some(kind) = Kind::titled(rom) {
            // The usual path has the one licensed game with pages.
            if kind == (Kind::Paged { fixed_first: true }) && rom.len() == SSF_SIZE {
                return None;
            }
            board.connect(kind);
        } else if board.connect_flash(rom, checksums, ram) {
            // It can write to what it shows.
        } else if rom.len() > 0x400000 {
            for (page, shown) in (0..).zip(&mut board.pages).skip(SLOT) {
                *shown = page;
            }
        } else if !(runs && switches_pages(rom)) && !unusual_ram(rom, checksums) {
            return None;
        }
        board.backed = ram.is_some();
        // GX: this game shows the ROM again above itself at first.
        let shown = ram.filter(|_| !titled(rom, b"SONIC THE HEDGEHOG 3"));
        board.connect_ram(shown, rom.len());
        if board.flash.is_some() {
            // Sectors keep what the game writes, even past the dump.
            // GX: only address lines that the ROM uses reach erased cells.
            let end = rom.len().max(board.sectors.end << 16);
            rom.resize(rom.len().next_power_of_two().min(end), 0xff);
            rom.resize(end, 0);
        }
        let has_ram = ram.is_some()
            || board.spi.is_some()
            || board.flash.is_some()
            || matches!(board.kind, Kind::Wd1601 | Kind::Mario64 | Kind::TopShooter);
        Some((board, has_ram))
    }

    /// Wire the ROM as a kind of board does when the power comes on.
    fn connect(&mut self, kind: Kind) {
        self.kind = kind;
        self.resets = kind.resets();
        match kind {
            Kind::Halver => self.regs = [0, 1, 0x1f, 0],
            Kind::Serial => self.spi = Some(Spi::new()),
            Kind::Sf004 => {
                self.regs = [0, SF_ON, 0, 0];
                self.sf004();
            }
            Kind::Realtec => self.pages[..SLOT].fill(BOOT),
            Kind::Mario64 => {
                self.pages.copy_within(..8, 8);
                self.pages[0x10..SLOT].fill(OPEN);
                self.regs = [0x0f, 0x0f, 0, 0];
                self.show_mario64();
            }
            _ => (),
        }
    }

    /// Boards that save to flash, or that share a circuit board with one.
    fn connect_flash(
        &mut self,
        rom: &[u8],
        checksums: (u16, u16),
        ram: Option<(u32, u32)>,
    ) -> bool {
        let name = &rom[0x182..0x18e];
        let game = |id| &rom[0x180..0x182] == b"GM" && contains(name, id);
        let (mut model, mut coloco) = (Model::Spansion, false);
        if game(b"00000000-42") {
            model = Model::St;
        } else if game(b"00000000-00") && matches!(checksums, (0xcdf5, 0x603a) | (0x6bd5, 0x1fea)) {
            self.sectors = 0x3f..0x40;
        } else if game(b"00000000-00") && checksums == (0x45c1, 0xc613) {
            self.kind = Kind::Flat;
            self.extend();
            self.sectors = 0x3f..0x40;
        } else if game(b"00000000-00") && checksums == (0x2284, 0x8dcf) {
            self.kind = Kind::Flat;
            self.extend();
            return true;
        } else if titled(rom, b"COLOCODX") {
            coloco = true;
            self.extend();
            self.sectors = 0x7e..0x80;
        } else if let (b"FL", Some((start, end))) = (&rom[0x1b0..0x1b2], ram)
            && (0x10000..=end).contains(&start)
            && end < 0x800000
        {
            for (page, shown) in (0..0x80).zip(&mut self.pages) {
                *shown = page;
            }
            self.sectors = start as usize >> 16..(end as usize >> 16) + 1;
        } else {
            return false;
        }
        self.flash = Some(Flash::new(model, coloco));
        true
    }

    fn new(len: usize) -> Self {
        let mut board = Self {
            kind: Kind::Usual,
            pages: [OPEN; PAGES],
            latch: 0,
            backed: false,
            resets: false,
            regs: [0; 4],
            size: len,
            sectors: 0..0,
            flash: None,
            spi: None,
        };
        board.restore_pages();
        board
    }

    /// A page number that wraps as address lines past the ROM do.
    fn wrapped(&self, page: usize) -> u8 {
        let pages = self.size.next_power_of_two().div_ceil(0x10000);
        (page & (pages - 1)).min(usize::from(BLANK)) as u8
    }

    fn restore_pages(&mut self) {
        for page in 0..SLOT {
            self.pages[page] = self.wrapped(page);
        }
    }

    /// Show ROM up to $7fffff.
    fn extend(&mut self) {
        for (page, shown) in (0..0x80).zip(&mut self.pages).skip(SLOT) {
            *shown = page;
        }
    }

    fn connect_ram(&mut self, ram: Option<(u32, u32)>, len: usize) {
        if self.flash.is_some() && !self.sectors.is_empty() {
            self.pages[self.sectors.start] = RAM;
            return;
        }
        let Some((start, _)) = ram else {
            return;
        };
        let page = start as usize >> 16;
        // SF boards connect theirs on request, or keep it past the slot.
        let hidden = matches!(self.kind, Kind::Sf004 | Kind::Mario64 | Kind::Serial)
            || (self.kind == Kind::Sf001 && page < SLOT);
        if (start as usize) < len || hidden || page >= 0x80 {
            return;
        }
        if page == LATCHED {
            self.latch = COVERED;
        } else {
            self.pages[page] = RAM;
        }
    }

    /// The reset button leaves most boards as they are.
    pub fn reset(&mut self) {
        if self.kind == Kind::Realtec {
            self.pages[..SLOT].fill(BOOT);
            self.regs = [0; 4];
        } else if self.resets {
            if matches!(self.kind, Kind::Scrambler { .. }) {
                self.regs[3] = 0;
            }
            let ram = self.pages;
            self.restore_pages();
            if self.kind == Kind::Wd1601 {
                self.pages[LATCHED..SLOT].copy_from_slice(&ram[LATCHED..SLOT]);
            }
        }
    }

    /// How much of the ROM shows at the same address.
    pub fn direct_end(&self) -> usize {
        let scrambled = matches!(self.kind, Kind::Scrambler { .. }) && self.regs[3] != 0;
        if scrambled || self.flash.is_some_and(|flash| flash.answers()) {
            return 0;
        }
        let mut pages = 0;
        while pages < SLOT
            && usize::from(self.pages[pages]) == pages
            && !(pages == LATCHED && self.latch & COVERED != 0)
        {
            pages += 1;
        }
        (pages << 16).min(self.size)
    }

    fn shown(&self, a: u32) -> u8 {
        let page = a as usize >> 16;
        if page == LATCHED && self.latch & COVERED != 0 {
            return RAM;
        }
        self.pages.get(page).copied().unwrap_or(OPEN)
    }

    fn rom_offset(&self, a: u32, page: u8) -> usize {
        let i = usize::from(page) << 16 | a as usize & 0xffff;
        if matches!(self.kind, Kind::Scrambler { .. }) && a < 0x100000 {
            // OR gates on the upper address lines.
            i | usize::from(self.regs[3]) << 15
        } else {
            i
        }
    }

    /// The byte in memory at an address, apart from the board's registers.
    pub fn peek(&self, a: u32, rom: &[u8], ram: &[u8]) -> Option<u8> {
        let i = match self.shown(a) {
            OPEN => return None,
            RAM => return Some(ram.get(a as usize & 0xffff).copied().unwrap_or(0xff)),
            BOOT => 0x7e000 | a as usize & 0x1fff,
            page => self.rom_offset(a, page),
        };
        // GX pads the ROM only as far as its address lines reach.
        let padding = if i < self.size.next_power_of_two() {
            0xff
        } else {
            0
        };
        Some(rom.get(i).copied().unwrap_or(padding))
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, a: u32) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        match self.shown(a) {
            OPEN => location("unmapped", a as usize),
            RAM => location("save", a as usize & 0xffff),
            BOOT => location("rom", 0x7e000 | a as usize & 0x1fff),
            page => location("rom", self.rom_offset(a, page)),
        }
    }

    /// Answer the 68000 or the Z80, or nothing if the bus is left alone.
    /// A byte is in the low half.
    pub fn read(
        &mut self,
        a: u32,
        word: bool,
        cells: &mut Cells<'_>,
        pad: u16,
    ) -> std::result::Result<u16, Open> {
        match self.registers(a, word, cells.ram, pad) {
            Reply::Value(value) if word => Ok(value),
            Reply::Value(value) => Ok(value & 0xff),
            Reply::Nothing(open) => Err(open),
            Reply::Memory if word => {
                let [high, low] = [a, a | 1].map(|a| self.peek(a, cells.rom, cells.ram));
                high.zip(low)
                    .map(|(high, low)| u16::from_be_bytes([high, low]))
                    .ok_or(Open::Bus)
            }
            Reply::Memory => {
                // GX: the first page repeats here for bytes, which the game
                // checks at startup. Words that it runs later don't.
                let mirrored = self.kind == Kind::Serial && a & 0xffff00 == 0x018100;
                let a = if mirrored { a & 0x7fff } else { a };
                self.peek(a, cells.rom, cells.ram)
                    .map(u16::from)
                    .ok_or(Open::Bus)
            }
        }
    }

    fn registers(&mut self, a: u32, word: bool, ram: &mut [u8], pad: u16) -> Reply {
        if a >= 0xa13000 {
            // This window puts a word's halves on their own byte lanes.
            return match self.select(a) {
                Some(value) if word || a & 1 != 0 => Reply::Value(value),
                Some(value) => Reply::Value(value >> 8),
                None if !self.selects() => Reply::Nothing(Open::Bus),
                None if word || a & 1 != 0 => Reply::Nothing(Open::Narrow),
                None => Reply::Value(0),
            };
        }
        if let Some(flash) = &self.flash
            && (a < 0x10000 || self.sectors.contains(&(a as usize >> 16)))
            && let Some(value) = flash.read(a >> 1)
        {
            return Reply::Value(if word || a & 1 != 0 {
                value
            } else {
                value >> 8
            });
        }
        let page = a >> 16;
        let found = |value: Option<u8>| match value {
            Some(value) => Reply::Value(value.into()),
            None => Reply::Nothing(Open::Narrow),
        };
        let listed = |values: Values| values.iter().find(|v| v.0 == a).map(|v| v.1);
        match self.kind {
            Kind::Fixed(values) if values.iter().any(|v| v.0 >> 16 == page) => {
                found(listed(values))
            }
            Kind::FixedHigh(values) if page == 0x40 => match listed(values) {
                Some(value) if word => Reply::Value(u16::from(value) << 8),
                Some(_) => Reply::Value(0),
                None => Reply::Nothing(Open::Wide),
            },
            Kind::Halves(low, high) if a & 0xf80000 == 0x480000 => {
                found(Some(if a & 0x40000 == 0 { low } else { high }))
            }
            Kind::Latches { paged } => match self.latch_at(a) {
                Some(i) => found(Some(self.regs[i])),
                None if page == 0x40 || paged && (0x40..0x70).contains(&page) => found(None),
                None => Reply::Memory,
            },
            Kind::Scrambler { registers: true } if page >= 0x60 => found(match a & 0xf00007 {
                0x600001 => Some(self.regs[0]),
                0x600003 => Some(self.regs[1]),
                0x600005 => Some(self.scrambled()),
                _ => None,
            }),
            Kind::Adder if page == 0x40 && a & 0xe == 2 => {
                Reply::Value(u16::from(self.regs[0]).wrapping_sub(1))
            }
            Kind::Adder if page == 0x40 => Reply::Nothing(Open::Wide),
            Kind::TopShooter if page == 0x20 => {
                if a >= 0x202000 {
                    return found(Some(ram[a as usize & 0xffff]));
                }
                found(coin_door(a as u8, pad))
            }
            Kind::Mario64 if page >> 4 == 6 => match page & 7 {
                0..4 => Reply::Memory,
                4 | 5 => Reply::Value(0),
                6 => {
                    let i = (a >> 1 & 7) as usize;
                    let (cell, more) = if i < 4 {
                        (6 + i / 2, i & 1)
                    } else {
                        (8, i - 4)
                    };
                    Reply::Value(u16::from(ram[cell]) + more as u16)
                }
                _ => Reply::Value(mario_sum(a, ram).into()),
            },
            _ => Reply::Memory,
        }
    }

    /// Whether the board has registers to read at $a130xx.
    fn selects(&self) -> bool {
        match self.kind {
            Kind::Fixed(values) => values.iter().any(|v| v.0 >= 0xa13000),
            Kind::Halver => true,
            _ => false,
        }
    }

    /// Reads of $a130xx, some of which choose pages.
    fn select(&mut self, a: u32) -> Option<u16> {
        let listed = |values: Values| values.iter().find(|v| v.0 == a).map(|v| v.1);
        match self.kind {
            Kind::Fixed(values) => listed(values).map(u16::from),
            Kind::Halver => {
                let i = [0xa13000, 0xa13002, 0xa1303e]
                    .iter()
                    .position(|&r| r == a)?;
                Some(u16::from(self.regs[i] >> 1))
            }
            Kind::Serial => self.spi.map(|spi| spi.out.into()),
            Kind::Sf004 => Some(u16::from(self.regs[0]) << 2),
            Kind::Radica { wide, .. } => {
                let index = (a >> 1) as usize & if wide { 0x3e } else { 0x3f };
                let end = if wide { LATCHED } else { SLOT };
                for page in 0..end {
                    self.pages[page] = (index | page) as u8;
                }
                self.pages[end..SLOT].fill(RAM);
                Some(0xffff)
            }
            Kind::Menu => {
                let bank = (a & 2) << 2 | a & 4 | (a & 0x10) >> 3 | (a & 0x20) >> 5;
                self.slide(bank as usize * 2);
                // The switches on the board offer the longest menu.
                Some(3)
            }
            _ => None,
        }
    }

    pub fn write(&mut self, a: u32, value: u16, word: bool, cells: &mut Cells<'_>) {
        if a >= 0xa13000 {
            return self.control(a, value, cells.ram);
        }
        let page = a as usize >> 16;
        if self.flash.is_some() && (page == 0 || self.sectors.contains(&page)) {
            // Only the low byte lane carries a write strobe.
            if word || a & 1 != 0 {
                self.write_flash(a, if word { value } else { value * 0x101 }, cells);
            }
            return;
        }
        match (self.kind, page) {
            (Kind::Sf001, 0) if self.regs[0] == 0 => return self.sf001(a, value),
            (Kind::Sf002, 0) => {
                let mask = if value & 0x80 != 0 { 0x1f } else { 0xff };
                for page in 0x20..0x3c {
                    self.pages[page] = page as u8 & mask;
                }
                return;
            }
            (Kind::Sf004, 0) if self.regs[1] & SF_LOCKED == 0 => {
                return self.write_sf004(a, value);
            }
            (Kind::Golden, 8) => {
                return self.slide(((value & 1) << 2 | (value & 0xc0) >> 6) as usize * 4);
            }
            (Kind::Realtec, 0x40) => return self.realtec(a, value),
            (Kind::Latches { paged: true }, 0x60..0x70) => {
                for page in 0..0x10 {
                    self.pages[page] = if value == 0 {
                        page as u8
                    } else {
                        value as u8 & 15
                    };
                }
                return;
            }
            (Kind::Latches { .. }, 0x40..0x60) => {
                if let Some(i) = self.latch_at(a) {
                    self.regs[i] = value as u8;
                }
                return;
            }
            (Kind::Scrambler { .. }, 0x70..0x80) => {
                self.regs[3] = value as u8 & 0x3f;
                return;
            }
            (Kind::Scrambler { registers: true }, 0x60..0x70) => {
                if matches!(a & 7, 1 | 3) {
                    self.regs[(a >> 1 & 1) as usize] = value as u8;
                }
                return;
            }
            (Kind::Adder, 0x40) => {
                match a & 14 {
                    0 => self.regs[0] = 0,
                    4..=10 if value & 1 != 0 => self.regs[0] |= 1 << ((a - 4) >> 1 & 3),
                    _ => (),
                }
                return;
            }
            (Kind::TopShooter, 0x20) => {
                if a >= 0x202000 {
                    cells.ram[a as usize & 0xffff] = value as u8;
                }
                return;
            }
            (Kind::Mario64, 0x60..0x70) => return self.mario64(a, value as u8, cells.ram),
            _ => (),
        }
        let [high, low] = value.to_be_bytes();
        if word {
            self.store(a, high, cells);
            self.store(a | 1, low, cells);
        } else {
            self.store(a, low, cells);
        }
    }

    fn store(&self, a: u32, value: u8, cells: &mut Cells<'_>) {
        let covered = a as usize >> 16 == LATCHED && self.latch & COVERED != 0;
        let cell = match self.shown(a) {
            RAM if covered && self.latch & PROTECTED != 0 => None,
            RAM if self.kind == Kind::Writable && self.regs[0] == LOCKED => None,
            RAM => cells.ram.get_mut(a as usize & 0xffff),
            BOOT | OPEN => None,
            page if self.kind == Kind::Writable && self.regs[0] == WRITABLE => {
                cells.rom.get_mut(self.rom_offset(a, page))
            }
            _ => None,
        };
        if let Some(cell) = cell {
            *cell = value;
        }
    }

    /// Writes to $a130xx.
    fn control(&mut self, a: u32, value: u16, ram: &mut [u8]) {
        match self.kind {
            Kind::Usual | Kind::Mario64 => match a & 0xff {
                0..0x60 => {
                    self.slide(a as usize & 0x3f);
                    self.resets = true;
                }
                0xf2.. => self.page(a, value),
                _ if !self.backed => (),
                _ => self.latch = value as u8 & (COVERED | PROTECTED),
            },
            Kind::Paged { fixed_first } if !fixed_first || a & 14 != 0 => self.page(a, value),
            Kind::Serial => match a & 0xff {
                register @ (3 | 5 | 7) => {
                    let first = 0x28 + (register as usize - 3) * 4;
                    for page in 0..8 {
                        self.pages[first + page] =
                            ((usize::from(value) & 15) * 8 + page).min(BLANK.into()) as u8;
                    }
                }
                9 => {
                    if let Some(spi) = &mut self.spi {
                        spi.write(value as u8, ram);
                    }
                }
                _ => (),
            },
            Kind::Halver => {
                let registers = [0xa13000, 0xa13002, 0xa1303e];
                if let Some(i) = registers.iter().position(|&r| r == a) {
                    self.regs[i] = value as u8;
                }
            }
            Kind::Wd1601 if a & 0xfe == 2 => {
                for page in 0..LATCHED {
                    self.pages[page] = (LATCHED + page) as u8;
                }
                self.pages[LATCHED..SLOT].fill(RAM);
            }
            Kind::Writable if a & 0xff == 0xf1 => {
                self.regs[0] = if value & 1 == 0 { WRITABLE } else { LOCKED };
            }
            _ => (),
        }
    }

    /// Start the ROM from another 64 KiB page.
    fn slide(&mut self, first: usize) {
        for page in 0..SLOT {
            self.pages[page] = ((first + page) & 0x3f) as u8;
        }
    }

    /// Show 512 KiB of ROM in one of eight windows.
    fn page(&mut self, a: u32, value: u16) {
        let window = (a as usize >> 1 & 7) * 8;
        for page in 0..8 {
            self.pages[window + page] = self.wrapped(usize::from(value) * 8 + page);
        }
    }

    fn latch_at(&self, a: u32) -> Option<usize> {
        match self.kind {
            Kind::Latches { paged: true } if a >> 20 == 4 => Some((a >> 2 & 3) as usize),
            Kind::Latches { paged: false } => match a & 0xfffffd {
                0x400000 => Some(0),
                0x400004 => Some(1),
                _ => None,
            },
            _ => None,
        }
    }

    fn scrambled(&self) -> u8 {
        let value = self.regs[0];
        match self.regs[1] & 3 {
            0 => value << 1,
            1 => value >> 1,
            2 => value.rotate_left(4),
            _ => value.reverse_bits(),
        }
    }

    fn realtec(&mut self, a: u32, value: u16) {
        let bits = (value as u8 & 3) << 1;
        match a {
            0x402000 => self.regs[1] = bits,
            0x404000 => self.regs[2] = bits,
            // Nothing changes again until the next reset.
            0x400000 if value & 1 != 0 && self.regs[0] == 0 => {
                let [_, forced, to, _] = self.regs;
                for page in 0..SLOT {
                    self.pages[page] = (page as u8 & 7 & !forced) | (to & forced);
                }
                self.regs[0] = 1;
            }
            _ => (),
        }
    }

    fn sf001(&mut self, a: u32, value: u16) {
        if a >> 8 & 15 != 14 {
            return;
        }
        // Later boards moved the RAM inside the slot, where it needs a switch.
        let ram = if self.pages[SLOT] == RAM { SLOT } else { 0x3c };
        for page in 0..SLOT {
            self.pages[page] = match page {
                _ if value & 0x40 != 0 => OPEN,
                0..4 if value & 0x80 != 0 => 0x38 + page as u8,
                _ if value & 0x80 != 0 && page >= ram => RAM,
                _ => page as u8,
            };
        }
        self.regs[0] = u8::from(value & 0x20 != 0);
    }

    fn write_sf004(&mut self, a: u32, value: u16) {
        let flags = &mut self.regs[1];
        let mut set = |flag: u8, on| *flags = *flags & !flag | if on { flag } else { 0 };
        match a >> 8 & 15 {
            13 => set(SF_RAM, value & 0x80 != 0),
            14 => {
                set(SF_ON, value & 0x20 == 0);
                if value & 0x20 == 0 {
                    set(SF_LINEAR, value & 0x40 != 0);
                }
                set(SF_LOCKED, value & 0x80 == 0);
            }
            15 => self.regs[0] = (value >> 4 & 7) as u8 * 4,
            _ => return,
        }
        self.sf004();
    }

    fn sf004(&mut self) {
        let [first, flags, ..] = self.regs;
        for page in 0..SLOT {
            let n = page as u8;
            self.pages[page] = match page {
                0..0x20 if flags & SF_ON == 0 => OPEN,
                0..0x14 if flags & SF_LINEAR != 0 => (first + n) & 0x1f,
                0..0x20 if flags & SF_LINEAR == 0 => first + (n & 3),
                0x20..0x30 if flags & SF_RAM != 0 => RAM,
                _ => OPEN,
            };
        }
    }

    fn mario64(&mut self, a: u32, value: u8, ram: &mut [u8]) {
        let bank = 8 + (value >> 2 & 7);
        let second = a & 2 != 0;
        match (a >> 16 & 7, second) {
            (0, true) => {
                match ram[0] & 7 {
                    0 => ram[6] = (ram[6] ^ ram[1] ^ value) & 0xfe,
                    1 => ram[7] = value & 0xfe,
                    7 => self.regs[1] = bank,
                    _ => (),
                }
                ram[1] = value;
            }
            (0, false) => ram[0] = value,
            (1, true) => ram[2] = value,
            (4, _) => ram[3 + usize::from(second)] = value,
            (7, false) => {
                ram[5] = value;
                if ram[2] & 0x80 != 0 {
                    self.regs[0] = bank;
                }
            }
            _ => (),
        }
        self.show_mario64();
    }

    fn show_mario64(&mut self) {
        for (n, page) in self.pages[0x60..0x70].iter_mut().enumerate() {
            *page = match n & 7 {
                bank @ 0..2 => self.regs[bank],
                _ => 0x0f,
            };
        }
    }

    fn write_flash(&mut self, a: u32, value: u16, cells: &mut Cells<'_>) {
        let Some(flash) = &mut self.flash else {
            return;
        };
        let command = flash.write(a >> 1, value);
        let page = a as usize >> 16;
        let at = a as usize & 0xfffe;
        match command {
            // GX protects the first sector, which holds the program.
            Command::Program if page > 0 => {
                self.hold_sector(page, cells);
                let cell = &mut cells.ram[at..at + 2];
                // Programming only clears bits.
                cell[0] &= (value >> 8) as u8;
                cell[1] &= value as u8;
            }
            Command::EraseSector if page > 0 => self.erase(page, cells),
            Command::EraseChip if !self.sectors.is_empty() => {
                self.erase(self.sectors.start, cells);
            }
            _ => (),
        }
    }

    /// Make a sector the one that the host saves, returning the last to ROM.
    fn hold_sector(&mut self, page: usize, cells: &mut Cells<'_>) {
        if self.pages[page] == RAM {
            return;
        }
        if let Some(last) = self.pages.iter().rposition(|&shown| shown == RAM) {
            self.pages[last] = last as u8;
            cells.rom[last << 16..][..RAM_BYTES].copy_from_slice(cells.ram);
        }
        cells
            .ram
            .copy_from_slice(&cells.rom[page << 16..][..RAM_BYTES]);
        self.pages[page] = RAM;
    }

    fn erase(&self, page: usize, cells: &mut Cells<'_>) {
        if self.pages[page] == RAM {
            cells.ram.fill(0xff);
        } else {
            cells.rom[page << 16..][..RAM_BYTES].fill(0xff);
        }
    }

    /// ROM that a program can change, and so a snapshot needs.
    fn changeable(&self) -> std::ops::Range<usize> {
        if self.kind == Kind::Writable {
            0..self.size
        } else {
            self.sectors.start << 16..self.sectors.end << 16
        }
    }

    const FIXED_BYTES: usize = PAGES + u8::SIZE + bool::SIZE + <[u8; 4]>::SIZE;

    pub fn state_bytes(&self) -> usize {
        Self::FIXED_BYTES
            + self.flash.map_or(0, |_| Flash::SIZE)
            + self.spi.map_or(0, |_| Spi::SIZE)
            + self.changeable().len()
    }

    pub fn encode(&self, rom: &[u8], w: &mut Writer<'_>) -> Result<()> {
        w.bytes(&self.pages)?;
        w.write(&self.latch)?;
        w.write(&self.resets)?;
        w.write(&self.regs)?;
        if let Some(flash) = &self.flash {
            flash.encode(w)?;
        }
        if let Some(spi) = &self.spi {
            spi.encode(w)?;
        }
        w.bytes(&rom[self.changeable()])
    }

    /// The board and the ROM that it had changed.
    pub fn decode<'a>(&self, r: &mut Reader<'a>) -> Result<(Self, &'a [u8])> {
        let mut pages = [0; PAGES];
        pages.copy_from_slice(r.bytes(PAGES)?);
        let latch = r.read()?;
        let resets = r.read()?;
        let regs: [u8; 4] = r.read()?;
        let flash = self.flash.map(|flash| flash.decode(r)).transpose()?;
        let spi = self.spi.map(|_| Spi::decode(r)).transpose()?;
        let known = |&page: &u8| page <= BLANK || page >= BOOT;
        // A page can only be where the board could have put it. Switching
        // pages can cover the one flash sector in RAM.
        let mut held = (0..PAGES).filter(|&page| pages[page] == RAM);
        let sectors_fit = self.flash.is_none()
            || self.sectors.is_empty()
            || (held.next().is_none_or(|page| self.sectors.contains(&page))
                && held.next().is_none());
        let registers_fit = self.kind != Kind::Sf004 || regs[0] & !0x1c == 0;
        if !pages.iter().all(known) || latch > 3 || !sectors_fit || !registers_fit {
            return Err(Error::new(
                r.position(),
                retroflux_state::Kind::Invariant("cartridge pages"),
            ));
        }
        let board = Self {
            pages,
            latch,
            resets,
            regs,
            flash,
            spi,
            sectors: self.sectors.clone(),
            ..*self
        };
        Ok((board, r.bytes(self.changeable().len())?))
    }

    /// Put back the ROM from a snapshot.
    pub fn restore_rom(&self, rom: &mut [u8], changed: &[u8]) {
        rom[self.changeable()].copy_from_slice(changed);
    }
}

const SF_ON: u8 = 1;
const SF_LINEAR: u8 = 2;
const SF_RAM: u8 = 4;
const SF_LOCKED: u8 = 8;

/// What an arcade cabinet's buttons and coin slots show.
fn coin_door(register: u8, pad: u16) -> Option<u8> {
    let low = |lines: [(u16, u8); 3]| {
        lines
            .into_iter()
            .filter(|&(button, _)| pad & button != 0)
            .fold(0xff, |value, (_, line)| value & !line)
    };
    Some(match register {
        0x43 => low([(0x40, 0x80), (0x10, 0x10), (0x80, 0x20)]),
        0x45 => low([(1, 8), (2, 0x10), (0, 0)]),
        0x47 => low([(8, 3), (0, 0), (0, 0)]),
        0x49 => low([(4, 3), (0x20, 1), (0, 0)]),
        0x51 => 0xa5,
        _ => return None,
    })
}

/// The arithmetic that Super Mario World 64 checks, on registers kept in RAM.
fn mario_sum(a: u32, ram: &mut [u8]) -> u8 {
    let sum = match (ram[2] & 0x80 != 0, ram[5] & 0x40 != 0) {
        (false, _) => 0,
        (true, true) => ram[3] & ram[4],
        (true, false) => !ram[3],
    };
    if a & 2 != 0 {
        return sum & 0x7f;
    }
    match ram[5] & 0xa0 {
        0xa0 => ram[8] = ram[4] << 2,
        0x80 => ram[6] = (ram[1] ^ ram[3] << 1) & 0xfe,
        _ => (),
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Linear;

    /// A cartridge whose every page starts with its own number.
    fn numbered(pages: usize) -> Vec<u8> {
        let mut rom = vec![0; pages << 16];
        for (n, page) in (0..).zip(rom.chunks_mut(0x10000)) {
            page[0] = n;
        }
        rom
    }

    /// Give a ROM the checksums that a board is known by.
    fn stamp(rom: &mut [u8], (header, sum): (u16, u16)) {
        rom[0x18e..0x190].copy_from_slice(&header.to_be_bytes());
        let missing = sum.wrapping_sub(word_sum(&rom[0x200..]));
        let old = u16::from_be_bytes([rom[0x200], rom[0x201]]);
        rom[0x200..0x202].copy_from_slice(&old.wrapping_add(missing).to_be_bytes());
    }

    fn known(pages: usize, checksums: (u16, u16)) -> Linear {
        let mut rom = numbered(pages);
        stamp(&mut rom, checksums);
        let board = Linear::new(&rom);
        assert!(board.mapper.is_some(), "{checksums:x?}");
        board
    }

    fn named(pages: usize, at: usize, name: &[u8]) -> Linear {
        let mut rom = numbered(pages);
        rom[at..at + name.len()].copy_from_slice(name);
        Linear::new(&rom)
    }

    fn byte(board: &mut Linear, a: u32) -> Option<u16> {
        board.mapped_read(a, false, 0).ok()
    }

    fn word(board: &mut Linear, a: u32) -> Option<u16> {
        board.mapped_read(a, true, 0).ok()
    }

    #[test]
    fn large_cartridges_show_all_their_rom() {
        let mut board = Linear::new(&numbered(0xa0));
        for page in [0, 0x3f, 0x40, 0x7f, 0x80, 0x9f] {
            assert_eq!(byte(&mut board, page << 16), Some(page as u16));
        }
        assert_eq!(board.direct_word(0x3f0000), Some(0x3f00));
    }

    #[test]
    fn large_cartridges_switch_half_megabyte_pages() {
        let mut board = Linear::new(&numbered(0x80));
        board.mapped_write(0xa130f3, 9, false);
        board.mapped_write(0xa130fe, 15, true);
        assert_eq!(byte(&mut board, 0x0f0000), Some(0x4f));
        assert_eq!(byte(&mut board, 0x380000), Some(0x78));
        assert_eq!(board.direct_word(0x80000), None);
        assert_eq!(board.direct_word(0x70000), Some(0x700));
        // Only boards that say so go back when the console is reset.
        board.reset();
        assert_eq!(byte(&mut board, 0x380000), Some(0x78));

        let mut board = named(0x20, 0x100, b"SEGA SSF        ");
        board.mapped_write(0xa130f1, 1, false);
        assert_eq!(byte(&mut board, 0), Some(8));
        board.reset();
        assert_eq!(byte(&mut board, 0), Some(0));
    }

    #[test]
    fn a_program_that_names_two_page_registers_can_use_them() {
        let mut rom = numbered(0x40);
        rom[0x300..0x304].copy_from_slice(&[0, 0xa1, 0x30, 0xfd]);
        assert!(Linear::new(&rom).mapper.is_none());
        rom[0x400..0x404].copy_from_slice(&[0, 0xa1, 0x30, 0xff]);
        let mut board = Linear::new(&rom);
        board.mapped_write(0xa130ff, 2, false);
        assert_eq!(byte(&mut board, 0x380000), Some(0x10));
    }

    #[test]
    fn copy_protection_reads_fixed_values() {
        let mut high = known(0x10, (0, 0x2d5c));
        assert_eq!(word(&mut high, 0x400002), Some(0xd300));
        let mut low = known(0x10, (0, 0x7037));
        assert_eq!(word(&mut low, 0x401000), Some(0xd3));
        assert_eq!(word(&mut low, 0x400002), None);
        let mut select = known(0x10, (0, 0x9d0e));
        assert_eq!(word(&mut select, 0xa13000), Some(0x0c));
        assert_eq!(byte(&mut select, 0xa13000), Some(0));
        assert_eq!(word(&mut select, 0x400006), Some(0xf0));
        let mut wide = known(0x10, (0, 0xd0a0));
        assert_eq!(word(&mut wide, 0x4bfffe), Some(0xaa));
        assert_eq!(word(&mut wide, 0x4c0000), Some(0xf0));
    }

    #[test]
    fn copy_protection_transforms_what_games_write() {
        let mut board = known(0x20, (0, 0x507c));
        board.mapped_write(0x600001, 0b1100_1010, false);
        for (mode, result) in [0b1001_0100, 0b0110_0101, 0b1010_1100, 0b0101_0011]
            .into_iter()
            .enumerate()
        {
            board.mapped_write(0x600003, mode as u16, false);
            assert_eq!(byte(&mut board, 0x600005), Some(result), "{mode}");
        }

        let mut board = known(0x10, (0, 0xc2f0));
        board.mapped_write(0x400004, 1, true);
        board.mapped_write(0x40000a, 1, true);
        assert_eq!(word(&mut board, 0x400002), Some(8));
        board.mapped_write(0x400000, 0xff, true);
        assert_eq!(word(&mut board, 0x400002), Some(0xffff));

        let mut board = known(0x10, (0, 0x021e));
        assert_eq!(word(&mut board, 0xa1303e), Some(15));
        board.mapped_write(0xa13000, 0x28, true);
        assert_eq!(word(&mut board, 0xa13000), Some(0x14));

        let mut board = known(0x10, (0, 0x8ec8));
        board.mapped_write(0x400000, 0x55, true);
        assert_eq!(word(&mut board, 0x400002), Some(0x55));
        assert_eq!(word(&mut board, 0x400004), Some(0));
    }

    #[test]
    fn bootleg_boards_choose_the_page_they_start_from() {
        let mut board = known(0x20, (0, 0x507c));
        board.mapped_write(0x700000, 6, true);
        assert_eq!(byte(&mut board, 0x40000), Some(7));
        assert_eq!(board.direct_word(0), None);
        board.reset();
        assert_eq!(byte(&mut board, 0x40000), Some(4));

        let mut board = known(0x10, (0x9490, 0x8180));
        board.mapped_write(0x600000, 5, true);
        assert_eq!(byte(&mut board, 0xf0000), Some(5));

        let mut board = known(0x40, (0, 0x2326));
        word(&mut board, 0xa13020);
        assert_eq!(byte(&mut board, 0), Some(0x10));
        assert_eq!(byte(&mut board, 0x10000), Some(0x11));

        let mut board = known(0x40, (0, 0x1f7f));
        word(&mut board, 0xa13012);
        assert_eq!(byte(&mut board, 0x10000), Some(9));
        board.mapped_write(0x200001, 0x5a, false);
        assert_eq!(byte(&mut board, 0x3f0001), Some(0x5a));

        let mut board = known(0x20, (0x3296, 0x2370));
        assert_eq!(word(&mut board, 0xa1300a), Some(3));
        assert_eq!(byte(&mut board, 0), Some(0x10));

        let mut board = known(0x20, (0xe43c, 0x886f));
        board.mapped_write(0x89000, 0x11, true);
        assert_eq!(byte(&mut board, 0), Some(0x10));
        board.reset();
        assert_eq!(byte(&mut board, 0), Some(0));
    }

    #[test]
    fn realtec_boards_start_from_their_last_pages_until_told() {
        let mut rom = numbered(8);
        rom[0x7e000] = 0xb0;
        stamp(&mut rom, (0, 0x06ab));
        let mut board = Linear::new(&rom);
        assert_eq!(byte(&mut board, 0), Some(0xb0));
        assert_eq!(byte(&mut board, 0x3f2000), Some(0xb0));
        board.mapped_write(0x402000, 1, true);
        board.mapped_write(0x404000, 1, true);
        board.mapped_write(0x400000, 1, true);
        assert_eq!(byte(&mut board, 0x10000), Some(3));
        assert_eq!(byte(&mut board, 0x40000), Some(6));
        board.mapped_write(0x402000, 0, true);
        board.mapped_write(0x400000, 1, true);
        assert_eq!(byte(&mut board, 0x10000), Some(3));
        board.reset();
        assert_eq!(byte(&mut board, 0), Some(0xb0));
    }

    #[test]
    fn sf_boards_hide_rom_and_ram_and_lock_their_switch() {
        let mut board = named(0x40, 0x180, b"SF 00-001-00");
        assert_eq!(board.save.len(), 0x10000);
        board.mapped_write(0x400001, 7, false);
        assert_eq!(byte(&mut board, 0x400001), Some(7));
        board.mapped_write(0xe00, 0x80, false);
        assert_eq!(byte(&mut board, 0x10000), Some(0x39));
        board.mapped_write(0xe00, 0x20, false);
        board.mapped_write(0xe00, 0x80, false);
        assert_eq!(byte(&mut board, 0x10000), Some(1));

        let mut board = named(0x40, 0x180, b"SF 00-002-00");
        board.mapped_write(0, 0x80, false);
        assert_eq!(byte(&mut board, 0x210000), Some(1));
        board.mapped_write(0, 0, false);
        assert_eq!(byte(&mut board, 0x210000), Some(0x21));

        let mut board = named(0x20, 0x180, b"SF 00-004-00");
        assert_eq!(byte(&mut board, 0x50000), Some(1));
        assert_eq!(byte(&mut board, 0x200001), None);
        board.mapped_write(0xd00, 0x80, false);
        board.mapped_write(0x200001, 9, false);
        assert_eq!(byte(&mut board, 0x210001), Some(9));
        board.mapped_write(0xe00, 0xc0, false);
        board.mapped_write(0xf00, 0x20, false);
        assert_eq!(word(&mut board, 0xa13000), Some(0x20));
        assert_eq!(byte(&mut board, 0x50000), Some(0xd));
        assert_eq!(byte(&mut board, 0x140000), None);
    }

    #[test]
    fn flash_saves_move_between_sectors() {
        let mut rom = numbered(0x20);
        rom[0x1b0..0x1bc].copy_from_slice(b"FL\0\0\0\x1e\0\0\0\x1f\xff\xff");
        let mut board = Linear::new(&rom);
        let unlock = |board: &mut Linear, command| {
            for (at, value) in [(0xaaa, 0xaa), (0x554, 0x55), (0xaaa, command)] {
                board.mapped_write(at, value, true);
            }
        };
        unlock(&mut board, 0x90);
        assert_eq!(word(&mut board, 0), Some(1));
        assert_eq!(word(&mut board, 2), Some(0x227e));
        board.mapped_write(0, 0xf0, true);
        assert_eq!(word(&mut board, 0), Some(0));

        unlock(&mut board, 0xa0);
        board.mapped_write(0x1e0010, 0x1234, true);
        assert_eq!(board.save[0x10..0x12], [0x12, 0x34]);
        // Bits stay clear until the sector is erased.
        unlock(&mut board, 0xa0);
        board.mapped_write(0x1e0010, 0xff00, true);
        assert_eq!(word(&mut board, 0x1e0010), Some(0x1200));

        unlock(&mut board, 0x80);
        board.mapped_write(0xaaa, 0xaa, true);
        board.mapped_write(0x554, 0x55, true);
        board.mapped_write(0x1f0000, 0x30, true);
        unlock(&mut board, 0xa0);
        board.mapped_write(0x1f0000, 0xabcd, true);
        assert_eq!(board.save[..2], [0xab, 0xcd]);
        assert_eq!(word(&mut board, 0x1e0010), Some(0x1200));
    }

    #[test]
    fn a_serial_chip_shares_the_page_registers() {
        let mut board = named(0x80, 0x182, b" T-574023-00");
        let mut send = |bits: u32, count: u32| {
            let mut read = 0;
            for i in (0..count).rev() {
                let data = (bits >> i & 1) as u16;
                board.mapped_write(0xa13009, 4 | data, false);
                board.mapped_write(0xa13009, 6 | data, false);
                read = read << 1 | word(&mut board, 0xa1300a).unwrap();
            }
            if count != 32 || bits >> 24 != 3 {
                board.mapped_write(0xa13009, 0xc, false);
            }
            read as u8
        };
        send(6, 8);
        send(0x0212_34a5, 32);
        assert_eq!(send(0x0312_3400, 32), 0xa5);
        assert_eq!(board.save[0x1234], 0xa5);
        board.mapped_write(0xa13003, 9, false);
        assert_eq!(byte(&mut board, 0x280000), Some(0x48));
    }

    #[test]
    fn writable_rom_and_arcade_inputs_answer() {
        let mut board = known(0x10, (0, 0xf9d1));
        board.mapped_write(0x50000, 0x1234, true);
        assert_eq!(word(&mut board, 0x50000), Some(0x500));
        board.mapped_write(0xa130f1, 0, false);
        board.mapped_write(0x50000, 0x1234, true);
        assert_eq!(word(&mut board, 0x50000), Some(0x1234));

        let mut board = known(0x10, (0xffff, 0x3632));
        assert_eq!(board.mapped_read(0x200043, false, 0x40), Ok(0x7f));
        assert_eq!(byte(&mut board, 0x200051), Some(0xa5));
        board.mapped_write(0x202001, 3, false);
        assert_eq!(byte(&mut board, 0x202001), Some(3));
    }

    #[test]
    fn a_board_with_arithmetic_shows_its_last_page_at_first() {
        let mut rom = numbered(0x10);
        rom[8..12].copy_from_slice(&[0x60, 0, 1, 0xf6]);
        stamp(&mut rom, (0, 0xf894));
        let mut board = Linear::new(&rom);
        assert_eq!(byte(&mut board, 0x600000), Some(15));
        assert_eq!(byte(&mut board, 0x90000), Some(1));
        assert_eq!(byte(&mut board, 0x100000), None);
        // The registers start with every bit set, which selects AND.
        board.mapped_write(0x610003, 0x80, false);
        board.mapped_write(0x640001, 0x0f, false);
        assert_eq!(byte(&mut board, 0x670001), Some(0x0f));
        board.mapped_write(0x670001, 4, false);
        assert_eq!(byte(&mut board, 0x600000), Some(9));
    }

    #[test]
    fn titles_without_ram_stay_without_it() {
        for (at, name) in [
            (0x150, &b"SONIC THE  HEDGEHOG 2"[..]),
            (0x150, b"SONIC & KNUCKLES"),
            (0x182, b" T-113016"),
        ] {
            let mut rom = numbered(0x10);
            rom[at..at + name.len()].copy_from_slice(name);
            for (i, register) in [(0x300, 0xfd), (0x400, 0xff)] {
                rom[i..i + 4].copy_from_slice(&[0, 0xa1, 0x30, register]);
            }
            let mut board = Linear::new(&rom);
            assert!(board.mapper.is_some());
            board.mapped_write(0xa130f1, 1, false);
            board.mapped_write(0x200000, 0x5a, false);
            assert_eq!(byte(&mut board, 0x200000), Some(0));
        }
    }

    #[test]
    fn unusual_headers_still_get_ram() {
        for (header, at) in [
            (b"RA\xf8\x20\0\x80\0\x01\0\x80\xff\xff", 0x200000),
            (b"RA\xf8\x20\0\x30\0\0\0\x20\0\0", 0x300000),
            (b"RA\xf8\x20\0\x20\0\0\0\x3f\xff\xff", 0x200000),
        ] {
            let mut rom = numbered(0x10);
            rom[0x1b0..0x1bc].copy_from_slice(header);
            let mut board = Linear::new(&rom);
            board.mapped_write(at, 0x5a, false);
            assert_eq!(byte(&mut board, at), Some(0x5a));
        }
    }

    #[test]
    fn a_snapshot_restores_pages_registers_and_changed_rom() {
        let mut rom = numbered(0x20);
        rom[0x1b0..0x1bc].copy_from_slice(b"FL\0\0\0\x1e\0\0\0\x1f\xff\xff");
        let boards = [
            Linear::new(&rom),
            known(0x10, (0, 0xf9d1)),
            named(0x80, 0x182, b" T-574023-00"),
        ];
        for mut board in boards {
            for (a, value) in [
                (0xa130f1, 0),
                (0xa13003, 2),
                (0xaab, 0xaa),
                (0x555, 0x55),
                (0xaab, 0xa0),
                (0x1f0001, 0x12),
                (0x50001, 0x34),
            ] {
                board.mapped_write(a, value, false);
            }
            let sizes = |board: &Linear| board.mapper.as_ref().unwrap().state_bytes();
            let mut bytes = vec![0; sizes(&board)];
            let mut w = Writer::new(&mut bytes);
            board.encode_mapper(&mut w).unwrap();
            w.finish().unwrap();
            let addresses = [0x50001, 0x1e0000, 0x1f0001, 0x280000];
            let before = addresses.map(|a| byte(&mut board, a));

            for (a, value) in [(0x50001, 0x77), (0xa13003, 1), (0xaab, 0xaa)] {
                board.mapped_write(a, value, false);
            }
            let mut r = Reader::new(&bytes);
            let restored = board.decode_mapper(&mut r).unwrap().unwrap();
            r.finish().unwrap();
            board.restore(0, Some(restored), None);
            assert_eq!(addresses.map(|a| byte(&mut board, a)), before);

            bytes[..PAGES].fill(0xb0);
            assert!(board.decode_mapper(&mut Reader::new(&bytes)).is_err());
        }
    }

    /// A snapshot of the board's mapper, restored into it.
    fn resume(board: &mut Linear) -> bool {
        let mapper = board.mapper.as_ref().unwrap();
        let mut bytes = vec![0; mapper.state_bytes()];
        let mut w = Writer::new(&mut bytes);
        board.encode_mapper(&mut w).unwrap();
        w.finish().unwrap();
        let decoded = board.decode_mapper(&mut Reader::new(&bytes));
        match decoded {
            Ok(Some(snapshot)) => board.restore(0, Some(snapshot), None),
            _ => return false,
        }
        true
    }

    #[test]
    fn flash_snapshots_load_after_pages_cover_the_sector() {
        let mut rom = numbered(0x20);
        rom[0x1b0..0x1bc].copy_from_slice(b"FL\xf8\x20\0\x1e\0\0\0\x1f\xff\xff");
        for hide in [
            |board: &mut Linear| board.mapped_write(0xa130f7, 1, false),
            |board: &mut Linear| {
                board.mapped_write(0xa13004, 0, false);
                board.reset();
            },
        ] {
            let mut board = Linear::new(&rom);
            assert!(resume(&mut board));
            hide(&mut board);
            assert!(resume(&mut board));
        }
    }

    #[test]
    fn snapshots_with_impossible_registers_are_refused() {
        let mut board = named(1, 0x180, b"SF 004");
        assert!(resume(&mut board));
        board.mapper.as_mut().unwrap().regs[0] = 0xff;
        assert!(!resume(&mut board));
    }

    #[test]
    fn only_untitled_large_cartridges_show_rom_past_the_slot() {
        let mut rom = numbered(0x80);
        assert_eq!(byte(&mut Linear::new(&rom), 0x400000), Some(0x40));
        rom[0x100..0x108].copy_from_slice(b"SEGA SSF");
        assert_eq!(byte(&mut Linear::new(&rom), 0x400000), None);
    }

    #[test]
    fn large_cartridges_with_serial_chips_show_all_their_rom() {
        for product in [b"T-81406-00  ", b"T-120096-50 "] {
            let mut rom = numbered(0x60);
            rom[0x182..0x18e].copy_from_slice(product);
            let board = Linear::new(&rom);
            assert!(board.mapper.is_none());
            for page in [0x1f, 0x40, 0x5f] {
                assert!(board.drives(page << 16));
                assert_eq!(board.read(page << 16), page as u8);
            }
        }
    }
}
