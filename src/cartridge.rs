//! Cartridge headers and physical board wiring. See NOTICE-Genesis-Plus-GX.md.
use crate::{
    i2c::{Model, Port, Wiring},
    svp::{self, Svp},
};
use retroflux_state::Reader;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum System {
    Sms,
    Gear,
    Genesis,
}

// GX 51348f6 core/loadrom.c: some 16-bit dumps store each word low byte first.
pub(crate) fn cartridge_bytes<'a>(rom: &'a [u8], requested: &str) -> std::borrow::Cow<'a, [u8]> {
    if matches!(requested, "auto" | "genesis")
        && valid_genesis_size(rom.len())
        && [0x100, 0x80100].into_iter().any(|offset| {
            rom.get(offset..offset + 16).is_some_and(|header| {
                header == b"ESAGM GE ARDVI E" || header.starts_with(b"ESAGG NESESI")
            })
        })
    {
        let mut decoded = rom.to_vec();
        for word in decoded.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
        return decoded.into();
    }
    rom.into()
}

const SSF_SIZE: usize = 0x500000;

fn valid_genesis_size(len: usize) -> bool {
    len.is_multiple_of(2) && matches!(len, 512..=0x400000 | SSF_SIZE)
}

// GX 51348f6 loadrom.c can inspect a filename. Our SDK receives only bytes.
// For missing region information require Z80 startup, VDP control writes
// and evidence of which physical Start/Pause circuit the program uses.
fn eight_bit_startup(rom: &[u8]) -> Option<System> {
    let bank = &rom[..rom.len().min(0x4000)];
    let reset = vector(bank, 0)?;
    let im1 = matches!(
        reset,
        [0xf3, 0xed, 0x56, ..] | [0xed, 0x56, 0xf3, ..] | [0xf3, 0x31, _, _, 0xed, 0x56, ..]
    );
    if !im1 || !bank.windows(2).any(|op| op == [0xd3, 0xbf]) {
        return None;
    }
    // IN A,($00); AND $80; JR Z/NZ tests the handheld Start bit.
    let start = bank
        .windows(5)
        .any(|op| matches!(op, [0xdb, 0, 0xe6, 0x80, 0x20 | 0x28]));
    let pause = vector(bank, 0x66).is_some_and(|handler| {
        handler
            .windows(2)
            .take(64)
            .any(|op| matches!(op, [0xed, 0x45] | [0xfb, 0xc9]))
    });
    match (start, pause) {
        (true, false) => Some(System::Gear),
        (false, true) => Some(System::Sms),
        _ => None,
    }
}

fn vector(bank: &[u8], offset: usize) -> Option<&[u8]> {
    let entry = bank.get(offset..)?;
    match entry {
        [0xc3, lo, hi, ..] => bank.get(usize::from(u16::from_le_bytes([*lo, *hi]))..),
        _ => Some(entry),
    }
}

// GX 51348f6 loadrom.c defaults to MD based on extension. Without a
// filename, accept a blank console name only when the other MD fields
// agree, including exact ROM extent and the standard work RAM window.
fn unnamed_genesis(rom: &[u8]) -> bool {
    valid_genesis_size(rom.len())
        && rom[0x100..0x110] == [b' '; 16]
        && &rom[0x110..0x113] == b"(C)"
        && &rom[0x180..0x183] == b"GM "
        && rom[0x1a0..0x1a4] == [0; 4]
        && rom[0x1a4..0x1a8] == (rom.len() as u32 - 1).to_be_bytes()
        && rom[0x1a8..0x1b0] == [0, 255, 0, 0, 0, 255, 255, 255]
}

impl System {
    pub fn resolve(rom: &[u8], requested: &str) -> Result<Self, &'static str> {
        let md = rom
            .get(0x100..0x110)
            .is_some_and(|s| s.trim_ascii_start().starts_with(b"SEGA"))
            || unnamed_genesis(rom);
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
                (false, None | Some(0)) => eight_bit_startup(rom)
                    .ok_or("ambiguous or missing Sega header; select the cartridge system")?,
                _ => return Err("ambiguous or missing Sega header; select the cartridge system"),
            },
            _ => return Err("unknown Sega system"),
        };
        match system {
            Self::Genesis if !valid_genesis_size(rom.len()) => {
                Err("invalid Genesis cartridge length")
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
        let mut board = Self {
            codemasters: codemasters_header(rom),
            serial: (gear && rom.len() > 0xc000 && crate::microwire::installed(rom))
                .then_some(crate::microwire::Microwire::NEW),
            rom: rom.into(),
            registers: [0; 4],
            pages: [0; 3],
            ram,
            save: vec![0xff; if rom.len() > 0xc000 { 32768 } else { 0 }].into_boxed_slice(),
        };
        board.reset_paging();
        board
    }

    pub fn reset_paging(&mut self) {
        let last = if self.codemasters || self.serial.is_some() {
            0
        } else {
            2
        };
        self.registers = [0, 0, 1, last];
        self.pages = [0, 1, last];
    }

    fn save_offset(&self, addr: usize) -> Option<usize> {
        if self.codemasters {
            return ((0xa000..0xc000).contains(&addr) && self.registers[2] & 0x80 != 0)
                .then_some(addr & 0x3fff);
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

    pub fn read(&self, address: u16) -> u8 {
        if address == 0x8000
            && let Some(chip) = self.serial
            && chip.enabled
        {
            return chip.read();
        }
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
            0..1024 if !self.codemasters => addr,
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
        if address == 0x8000 && self.serial.is_some_and(|chip| chip.enabled) {
            return location("microwire", 0);
        }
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
        if let Some(chip) = &mut self.serial {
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
                }
                _ => {}
            }
        } else if self.codemasters {
            if matches!(addr, 0 | 0x4000 | 0x8000) {
                let window = addr >> 14;
                self.registers[window + 1] = value;
                self.pages[window] = value;
            }
        } else if addr >= 0xfffc && !self.save.is_empty() {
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

// GX 51348f6 md_cart.c: VA20 selects one of two 256 KiB halves. Identify
// compact dumps by the declared CPU span and checksum of both packed halves,
// not a product code. Already expanded images keep their linear layout.
fn split_rom(rom: &[u8]) -> bool {
    rom.len() == 0x80000
        && rom[0x1a0..0x1a8] == [0, 0, 0, 0, 0, 0x13, 0xff, 0xff]
        && rom[0x200..]
            .as_chunks::<2>()
            .0
            .iter()
            .fold(0u16, |sum, &word| {
                sum.wrapping_add(u16::from_be_bytes(word))
            })
            == u16::from_be_bytes([rom[0x18e], rom[0x18f]])
}

// GX 51348f6 loadrom.c: the 12-byte product field includes the revision.
// Compare complete board IDs, not prefixes or text from the title fields.
// Acclaim separates the revision with a space instead of a dash.
fn product(rom: &[u8]) -> &[u8] {
    let field = rom[0x182..0x18e].trim_ascii();
    match field {
        [id @ .., b'-' | b' ', a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            id.trim_ascii_end()
        }
        _ => field,
    }
}

// GX eeprom_i2c.c board catalog. Some cartridges don't declare backup
// storage. Respect parallel-RAM conversions of the Sega boards.
fn serial_board(product: &[u8], rom: &[u8], parallel: bool) -> Option<Port> {
    let (wiring, model) = match product {
        b"T-120106" => (Wiring::Codemasters, Model::C24C08),
        b"T-120096" => (Wiring::Codemasters, Model::C24C16),
        b"T-120146" => (Wiring::Codemasters, Model::C24C65),
        b"00000000" if rom.starts_with(b"DNLD") => match rom[0x18e..0x190] {
            [0x16, 0x8b] => (Wiring::Codemasters, Model::C24C08),
            [0x16, 0x5e] => (Wiring::Codemasters, Model::C24C16),
            _ => return None,
        },
        b"T-12046" | b"T-12053" | b"G-4060" if parallel => return None,
        b"T-12046" | b"T-12053" | b"G-4060" | b"MK-1215" | b"MK-1228" | b"G-5538" | b"PR-1993"
        | b"00001211" | b"00004076" | b"G-4524" | b"00054503" => (Wiring::Sega, Model::X24C01),
        b"T-50176" | b"T-50396" | b"T-50446" | b"T-50516" | b"T-50606" => {
            (Wiring::Ea, Model::X24C01)
        }
        b"T-81033" | b"T-081326" => (Wiring::Acclaim16, Model::X24C02),
        b"T-081276" => (Wiring::Acclaim32, Model::C24C02),
        b"T-81406" => (Wiring::Acclaim32, Model::C24C04),
        b"T-081586" => (Wiring::Acclaim32, Model::C24C16),
        b"T-81476" | b"T-81576" => (Wiring::Acclaim32, Model::C24C65),
        _ => return None,
    };
    Some(Port::new(wiring, model))
}

// GX eeprom_i2c.c: Codemasters boards with two more control ports.
fn j_cart(product: &[u8], rom: &[u8]) -> bool {
    let checksum = &rom[0x18e..0x190];
    match product {
        b"T-120096" | b"T-120066" | b"T-123456" => true,
        b"00000000" => {
            matches!(&rom[..4], b"DNLD" | b"\xff\xff\xff\xfc")
                && matches!(checksum, [0x16, 0x8b | 0x5e])
        }
        _ => product.starts_with(b"XXXXXXXX") && checksum == [0xdf, 0x39],
    }
}

// GX sram.c: odd-lane RAM on boards whose header omits or misstates it.
fn catalog_sram(product: &[u8], len: usize) -> Option<(u32, u32)> {
    match product {
        b"ACLD007" => Some((0x200001, 0x200fff)),
        b"T-50086" | b"T-50286" | b"T-26013" => Some((0x200001, 0x203fff)),
        // A lock-on image includes the attached cartridge's RAM.
        b"MK-1563" if len == 0x400000 => Some((0x200001, 0x203fff)),
        _ => None,
    }
}

// Boards that GX excludes from undeclared RAM: 00001051 and T-113016 have
// none, MK-1563 has a lock-on connector there.
fn no_sram(product: &[u8]) -> bool {
    matches!(product, b"00001051" | b"T-113016" | b"MK-1563")
}

/// Where a parallel RAM access lands.
enum Cell {
    /// Declared by the header, and so part of the host's save.
    Save(usize),
    /// The rest of the 64 KiB bank.
    Bank(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Linear,
    DefaultSram,
    Catalog,
    Split,
    EaSram { packed: bool },
}

/// Genesis cartridge with optional backup storage. A single parallel byte
/// lane has half as many physical cells as the address span.
pub(crate) struct Linear {
    rom: Box<[u8]>,
    direct_end: usize,
    mirror: usize,
    start: u32,
    end: u32,
    shift: u32,
    pub control: u8,
    pub banks: Option<[u8; 7]>,
    layout: Layout,
    pub serial: Option<Port>,
    /// Two more control ports share the serial read window.
    pub j_cart: bool,
    /// RAM repeats up to $3fffff, past the bank its latch switches.
    repeats: bool,
    pub save: Box<[u8]>,
    // GX md_cart.c backs the whole bank with RAM, whatever the header says,
    // and some games probe beyond the declared cells. Empty if none are left.
    pub bank: Box<[u8]>,
    /// Boxed to keep the fields every bus access needs together.
    pub svp: Option<Box<Svp>>,
}

impl Linear {
    pub const POWER_BANKS: [u8; 7] = [1, 2, 3, 4, 5, 6, 7];

    pub fn new(rom: &[u8]) -> Self {
        let address = |i: usize| u32::from_be_bytes([0, rom[i + 1], rom[i + 2], rom[i + 3]]);
        let (start, end) = (address(0x1b4), address(0x1b8));
        let backup = &rom[0x1b0..0x1b2] == b"RA";
        // GX eeprom_i2c_init: restrict the header fallback to Sega's
        // two-megabyte ROM window and low-byte serial port.
        let product = product(rom);
        let parallel = backup && end.saturating_sub(start) > 2;
        let serial = serial_board(product, rom, parallel).or_else(|| {
            (rom.len() <= 0x200000
                && backup
                && matches!(start, 0x200000 | 0x200001)
                && start <= end
                && (rom[0x1b2] == 0xe8 || end - start < 2))
                .then_some(Port::new(Wiring::Sega, Model::X24C01))
        });
        // GX trusts a declared range on every catalog board but T-26013.
        let catalog =
            catalog_sram(product, rom.len()).filter(|_| backup == (product == b"T-26013"));
        let split = split_rom(rom);
        // GX 51348f6 sram_init and md_cart_init: a board without a
        // backup declaration can still decode a full 64 KiB RAM bank
        // above ROM. Excluding it needs positive evidence of other wiring.
        let default_sram = rom.len() <= 0x200000
            && serial.is_none()
            && catalog.is_none()
            && !backup
            && !split
            && &rom[0x1b0..0x1b2] != b"FL"
            && !no_sram(product);
        let (start, end) = if default_sram {
            (0x200000, 0x20ffff)
        } else {
            catalog.unwrap_or((start, end))
        };
        let shift = u32::from(start & 1 == end & 1);
        let size = if let Some(port) = &serial {
            port.size() as u32
        } else if default_sram {
            65536
        } else if (backup || catalog.is_some())
            && start <= end
            && end < 0x800000
            && end - start < 65536
            && (catalog.is_some() || rom[0x1b2] & 0x18 != 8)
        {
            ((end - start) >> shift) + 1
        } else {
            0
        };
        // GX md_cart.c: these EA boards decode a megabyte-wide RAM
        // window between a 2 MiB and a 1 MiB mask ROM.
        let layout = if default_sram {
            Layout::DefaultSram
        } else if split {
            Layout::Split
        } else if catalog.is_some() || product == b"MK-1563" {
            Layout::Catalog
        } else if matches!(product, b"T-172026" | b"T-172116")
            && matches!(rom.len(), 0x300000 | 0x400000)
            && size != 0
            && start >> 16 == 0x20
            && end >> 16 == 0x20
        {
            // GX checks for erased data at the start of the RAM hole;
            // compact dumps can also be padded to 4 MiB at the end.
            Layout::EaSram {
                packed: rom[0x200000] != 0xff,
            }
        } else {
            Layout::Linear
        };
        // The prefix before the first possible overlay is always ROM, even
        // when software changes the SRAM control or SSF page registers.
        let mut direct_end = match (layout, rom.len()) {
            (Layout::Split, _) => 0x40000,
            (Layout::EaSram { .. }, _) => 0x200000,
            (_, SSF_SIZE) => 0x80000,
            (_, len) => len,
        };
        if serial.is_some() {
            direct_end = direct_end.min(0x200000);
        } else if size != 0 {
            direct_end = direct_end.min((start & !0xffff) as usize);
        }
        let svp = svp::installed(rom).then(|| Box::new(Svp::new(rom)));
        if svp.is_some() {
            direct_end = direct_end.min(0x300000);
        }
        Self {
            rom: rom.into(),
            direct_end,
            // The lock-on connector, not a ROM mirror, answers above 2 MiB.
            mirror: if product == b"MK-1563" {
                0x3fffff
            } else {
                rom.len().next_power_of_two() - 1
            },
            start,
            end,
            shift,
            control: u8::from(
                start as usize >= rom.len() || matches!(layout, Layout::EaSram { .. }),
            ),
            layout,
            j_cart: j_cart(product, rom),
            repeats: product == b"T-119186" && start as usize >= rom.len(),
            bank: if serial.is_none() && size != 0 && size != 65536 {
                vec![0xff; 65536].into_boxed_slice()
            } else {
                Box::default()
            },
            serial,
            svp,
            banks: (rom.len() == SSF_SIZE).then_some(Self::POWER_BANKS),
            save: vec![0xff; size as usize].into_boxed_slice(),
        }
    }

    /// Give the DSP its share of a scanline.
    pub fn run_svp(&mut self) {
        if let Some(svp) = &mut self.svp {
            svp.run_line(&self.rom);
        }
    }

    pub fn restore_svp(&self, r: &mut Reader<'_>) -> retroflux_state::Result<Option<Box<Svp>>> {
        self.svp
            .as_ref()
            .map(|_| Svp::decode(&self.rom, r).map(Box::new))
            .transpose()
    }

    #[inline]
    pub fn direct_word(&self, addr: u32) -> Option<u16> {
        let i = addr as usize;
        if i + 1 >= self.direct_end {
            return None;
        }
        Some(u16::from_be_bytes([self.rom[i], self.rom[i + 1]]))
    }

    pub fn default_sram(&self) -> bool {
        self.layout == Layout::DefaultSram
    }

    pub fn catalog(&self) -> bool {
        self.layout == Layout::Catalog
    }

    pub fn ea_sram(&self) -> bool {
        matches!(self.layout, Layout::EaSram { .. })
    }

    fn mirrored(&self, addr: u32) -> bool {
        let end = if self.repeats { 0x400000 } else { 0x300000 };
        (self.repeats || self.ea_sram()) && (0x210000..end).contains(&addr)
    }

    fn cell(&self, addr: u32) -> Option<Cell> {
        if self.serial.is_some() || self.save.is_empty() {
            return None;
        }
        // The Sega control latch only switches bank $20, not its mirrors.
        let addr = if self.mirrored(addr) {
            addr & 0x20ffff
        } else if self.control & 1 == 0 {
            return None;
        } else {
            addr
        };
        if (self.start..=self.end).contains(&addr) {
            let offset = addr - self.start;
            if offset & self.shift == 0 {
                return Some(Cell::Save((offset >> self.shift) as usize));
            }
        }
        (!self.bank.is_empty() && addr >> 16 == self.start >> 16)
            .then_some(Cell::Bank(addr as usize & 0xffff))
    }

    /// Whether anything on the cartridge drives a read of this address.
    pub fn drives(&self, addr: u32) -> bool {
        addr < 0x400000 || self.cell(addr).is_some()
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, addr: u32) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        if self.serial_reads(addr) {
            location("i2c", 0)
        } else if let Some(dram) = self.svp.as_ref().and_then(|_| Svp::location(addr)) {
            dram
        } else if let Some(cell) = self.cell(addr) {
            match cell {
                Cell::Save(i) => location("save", i),
                Cell::Bank(i) => location("sram", i),
            }
        } else if let Some(i) = self.rom_offset(addr) {
            location("rom", i)
        } else {
            location("unmapped", addr as usize)
        }
    }
    // GX 51348f6 md_cart.c mapper_ssf2_w: seven switchable 512 KiB
    // windows. The reset vectors in window zero are always fixed.
    pub fn write_control(&mut self, addr: u32, value: u8) {
        if let Some(banks) = &mut self.banks {
            let window = (addr as usize >> 1) & 7;
            if window != 0 {
                banks[window - 1] = value & 15;
            }
        } else if addr == 0xa130f1 {
            self.control = value;
        }
    }

    fn rom_offset(&self, addr: u32) -> Option<usize> {
        match self.layout {
            Layout::Split if addr < 0x400000 => {
                return Some(((addr as usize & 0x100000) >> 2) | (addr as usize & 0x3ffff));
            }
            Layout::EaSram { packed } => {
                // Neither mask ROM drives the unused byte lane of the RAM
                // window. Don't leak packed upper ROM data through that lane.
                if self.mirrored(addr) || (addr >> 16 == 0x20 && self.control & 1 != 0) {
                    return None;
                }
                if packed && (0x300000..0x400000).contains(&addr) {
                    return Some(addr as usize - 0x100000);
                }
            }
            _ => {}
        }
        if let Some(banks) = &self.banks
            && (0x80000..0x400000).contains(&addr)
        {
            let page = banks[(addr as usize >> 19) - 1];
            return Some((usize::from(page) << 19) | (addr as usize & 0x7ffff));
        }
        Some(addr as usize & self.mirror)
    }

    pub fn serial_reads(&self, addr: u32) -> bool {
        self.serial.as_ref().is_some_and(|port| port.reads(addr))
    }

    pub fn read(&self, addr: u32) -> u8 {
        if let Some(port) = &self.serial
            && port.reads(addr)
        {
            return port.read(addr, &self.save);
        }
        if let Some(value) = self.svp.as_ref().and_then(|svp| svp.read(addr)) {
            return value;
        }
        match self.cell(addr) {
            Some(Cell::Save(i)) => return self.save[i],
            Some(Cell::Bank(i)) => return self.bank[i],
            None => {}
        }
        self.rom_offset(addr)
            .and_then(|i| self.rom.get(i))
            .copied()
            .unwrap_or(0xff)
    }

    /// Return the physical save offset and byte change for diagnostics.
    pub fn write(&mut self, addr: u32, value: u8) -> Option<(usize, u8, u8)> {
        if let Some(svp) = &mut self.svp
            && svp.write(addr, value)
        {
            return None;
        }
        let (i, byte) = if let Some(port) = &mut self.serial {
            port.write8(addr, value)?
        } else {
            if self.control & 2 != 0 && !self.mirrored(addr) {
                return None;
            }
            match self.cell(addr)? {
                Cell::Save(i) => (i, value),
                Cell::Bank(i) => {
                    self.bank[i] = value;
                    return None;
                }
            }
        };
        Some(self.store(i, byte))
    }

    /// Word writes reach serial boards as one strobe, not two bytes.
    pub fn write_serial_word(&mut self, addr: u32, value: u16) -> Option<(usize, u8, u8)> {
        let (i, byte) = self.serial.as_mut()?.write16(addr, value)?;
        Some(self.store(i, byte))
    }

    fn store(&mut self, i: usize, byte: u8) -> (usize, u8, u8) {
        (i, std::mem::replace(&mut self.save[i], byte), byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headerless_pause_handler_identifies_sms_after_a_reset_jump() {
        let mut rom = vec![0; 32768];
        rom[..3].copy_from_slice(&[0xc3, 0x80, 0x01]);
        rom[0x180..0x185].copy_from_slice(&[0xf3, 0xed, 0x56, 0xd3, 0xbf]);
        assert!(System::resolve(&rom, "auto").is_err());
        rom[0x66..0x69].copy_from_slice(&[0xc3, 0, 2]);
        rom[0x200..0x204].copy_from_slice(&[0xf5, 0xf1, 0xed, 0x45]);
        assert_eq!(System::resolve(&rom, "auto"), Ok(System::Sms));
        assert_eq!(System::resolve(&rom, "gg"), Ok(System::Gear));
        rom[0x67..0x69].fill(0xff);
        assert!(System::resolve(&rom, "auto").is_err());
    }

    #[test]
    fn handheld_start_poll_disambiguates_unspecified_region() {
        let mut rom = vec![0; 32768];
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[..5].copy_from_slice(&[0xed, 0x56, 0xf3, 0xd3, 0xbf]);
        assert!(System::resolve(&rom, "auto").is_err());
        rom[0x210..0x215].copy_from_slice(&[0xdb, 0, 0xe6, 0x80, 0x20]);
        assert_eq!(System::resolve(&rom, "auto"), Ok(System::Gear));
        rom[0x7fff] = 0x40;
        assert_eq!(System::resolve(&rom, "auto"), Ok(System::Sms));
    }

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
    fn blank_console_field_requires_a_consistent_genesis_header() {
        let mut rom = vec![0; 32768];
        rom[0x100..0x110].fill(b' ');
        rom[0x110..0x113].copy_from_slice(b"(C)");
        rom[0x180..0x183].copy_from_slice(b"GM ");
        rom[0x1a4..0x1a8].copy_from_slice(&0x7fffu32.to_be_bytes());
        rom[0x1a8..0x1b0].copy_from_slice(&[0, 255, 0, 0, 0, 255, 255, 255]);
        assert_eq!(System::resolve(&rom, "auto"), Ok(System::Genesis));
        assert!(System::resolve(&rom[..0x1a5], "auto").is_err());
        rom[0x1a7] = 0;
        assert!(System::resolve(&rom, "auto").is_err());
        rom[0x1a7] = 255;
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[0x7fff] = 0x40;
        assert!(System::resolve(&rom, "auto").is_err());
        assert_eq!(System::resolve(&rom, "sms"), Ok(System::Sms));
    }

    #[test]
    fn microwire_uses_serial_io_instead_of_parallel_ram() {
        let mut board = Sega8::new(&vec![0x55; 65536], true);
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
        let board = Sega8::new(&rom, false);
        assert_eq!(board.read(0x8000), 2);
    }

    #[test]
    fn codemasters_pages_include_vectors_and_leave_work_ram_alone() {
        let mut board = Sega8::new(&codemasters_rom(), true);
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
        let mut board = Sega8::new(&codemasters_rom(), false);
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
    fn sega_serial_board_catalog_supplies_missing_wiring_but_preserves_sram_conversions() {
        let mut rom = vec![0; 512];
        for product in [b" 00004076-00", b" G-4524  -00", b" MK-1215 -00"] {
            rom[0x182..0x18e].copy_from_slice(product);
            let mut board = Linear::new(&rom);
            assert_eq!(board.save.len(), 128);
            assert_eq!(board.read(0x200001), 1);
            board.write(0x200001, 2);
            assert_eq!(board.read(0x3fffff), 0);
        }
        rom[0x182..0x18e].copy_from_slice(b" G-4060  -00");
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\0\x07");
        assert_eq!(Linear::new(&rom).save.len(), 4);
        rom[0x182..0x18e].copy_from_slice(b" MK-12150-00");
        rom[0x1b0..0x1bc].fill(0);
        assert!(Linear::new(&rom).serial.is_none());
    }

    #[test]
    fn ea_sram_window_separates_two_rom_chips_in_packed_and_expanded_dumps() {
        for (len, upper) in [
            (0x300000, 0x200000),
            (0x400000, 0x300000),
            (0x400000, 0x200000),
        ] {
            let mut rom = vec![0xff; len];
            rom[0x182..0x18e].copy_from_slice(b" T-172026-00");
            rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\xff\xff");
            rom[upper..upper + 2].copy_from_slice(&[0x60, 0xfe]);
            let mut board = Linear::new(&rom);
            assert_eq!(board.direct_word(0x200000), None);
            assert_eq!(board.read(0x200000), 0xff); // upper chip isn't selected by the RAM window
            assert_eq!(board.read(0x300000), 0x60);
            assert_eq!(board.read(0x300001), 0xfe);
            assert_eq!(board.save.len(), 0x8000);
            board.write(0x2fffff, 0x5a);
            assert_eq!(board.read(0x20ffff), 0x5a);
            assert_eq!(board.read(0x21ffff), 0x5a);
            board.write_control(0xa130f1, 3);
            board.write(0x20ffff, 0);
            assert_eq!(board.read(0x20ffff), 0x5a);
            board.write(0x21ffff, 0x37);
            assert_eq!(board.read(0x20ffff), 0x37);
            board.write_control(0xa130f1, 0);
            assert_eq!(board.read(0x20ffff), 0xff);
            assert_eq!(board.read(0x21ffff), 0x37);
        }
    }

    #[test]
    fn serial_eeprom_header_maps_a_serial_port_not_parallel_ram() {
        let mut rom = vec![0; 512];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\0\x20\0\x01\0\x20\0\x01");
        let mut board = Linear::new(&rom);
        assert_eq!(board.save.len(), 128);
        assert_eq!(board.read(0x200001), 1);
        board.write(0x200001, 2); // START, not a parallel byte store.
        assert_eq!(board.read(0x3fffff), 0);
        assert!(board.save.iter().all(|&v| v == 0xff));
    }

    #[test]
    fn split_rom_selects_chip_half_with_va20_instead_of_va18() {
        let mut rom = vec![0; 0x80000];
        rom[0x1a4..0x1a8].copy_from_slice(&0x13ffffu32.to_be_bytes());
        rom[0x200] = 0x12;
        rom[0x40200] = 0x34;
        rom[0x18e..0x190].copy_from_slice(&0x4600u16.to_be_bytes());
        let board = Linear::new(&rom);
        for mirror in [0, 0x40000, 0x80000, 0xc0000, 0x200000] {
            assert_eq!(board.read(mirror + 0x200), 0x12);
            assert_eq!(board.read(mirror + 0x100200), 0x34);
        }
        rom[0x18f] ^= 1;
        assert_eq!(Linear::new(&rom).read(0x40200), 0x34);
        rom[0x18f] ^= 1;
        rom[0x1a4..0x1a8].copy_from_slice(&0x7ffffu32.to_be_bytes());
        assert_eq!(Linear::new(&rom).read(0x40200), 0x34);
    }

    #[test]
    fn default_sram_begins_after_two_megabytes_and_uses_both_lanes() {
        let mut rom = vec![0; 0x200000];
        let mut board = Linear::new(&rom);
        assert_eq!(board.save.len(), 65536);
        assert_eq!(board.read(0x200000), 0xff);
        board.write(0x200000, 0x12);
        board.write(0x20ffff, 0x34);
        assert_eq!((board.save[0], board.save[65535]), (0x12, 0x34));
        assert_eq!(board.read(0x210000), 0);
        board.write_control(0xa130f1, 0);
        assert_eq!(board.read(0x200000), 0);
        board.write_control(0xa130f1, 3);
        board.write(0x200000, 0x56);
        assert_eq!(board.read(0x200000), 0x12);

        rom[0x182..0x18e].copy_from_slice(b" MK-1215 -00");
        assert_eq!(Linear::new(&rom).save.len(), 128);
        rom[0x182..0x18e].fill(0);
        rom[0x1b0..0x1b2].copy_from_slice(b"FL");
        assert!(Linear::new(&rom).save.is_empty());
        rom[0x1b0..0x1b2].fill(0);
        rom.extend_from_slice(&[0x12, 0x34]);
        assert!(Linear::new(&rom).save.is_empty());
    }

    #[test]
    fn a_backup_header_outranks_the_catalog_except_on_the_known_bad_board() {
        for (product, cells) in [(b" T-50286-01 ", 0x1000), (b" T-26013-00 ", 0x2000)] {
            let mut rom = vec![0; 0x100000];
            rom[0x182..0x18e].copy_from_slice(product);
            rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\x1f\xff");
            assert_eq!(Linear::new(&rom).save.len(), cells);
        }
    }

    #[test]
    fn undeclared_sram_follows_the_board_catalog() {
        let board = |product: &[u8], len: usize| {
            let mut rom = vec![0; len];
            rom[0x182..0x18e].copy_from_slice(product);
            Linear::new(&rom)
        };
        for (product, len, cells) in [
            (b" T-50286 -00", 0x100000, 0x2000), // odd-lane 8 KiB
            (b" T-50086 -02", 0x80000, 0x2000),
            (b" ACLD007 -00", 0x100000, 0x800),
            (b" T-50406 -01", 0x100000, 0x10000), // uncatalogued: both lanes
            (b" T-113016   ", 0x100000, 0),       // boards without RAM
            (b" 00001051-02", 0x100000, 0),
            (b" MK-1563 -00", 0x200000, 0),
        ] {
            let mut board = board(product, len);
            assert_eq!(board.save.len(), cells, "{product:?}");
            board.write(0x200001, 0x5a);
            assert_eq!(board.read(0x200001) == 0x5a, cells != 0);
        }
    }

    #[test]
    fn lock_on_sram_waits_for_the_latch_and_the_connector_is_not_mirrored() {
        let mut rom = vec![0x11; 0x400000];
        rom[0x182..0x18e].copy_from_slice(b" MK-1563 -00");
        let mut board = Linear::new(&rom);
        assert_eq!(board.save.len(), 0x2000);
        assert_eq!(board.read(0x200001), 0x11);
        board.write_control(0xa130f1, 1);
        assert_eq!(board.read(0x200001), 0xff);
        assert_eq!(Linear::new(&rom[..0x200000]).read(0x200001), 0xff);
    }

    #[test]
    fn declared_sram_answers_across_its_whole_bank_without_growing_the_save() {
        let mut rom = vec![0; 0x200000];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\x3f\xff");
        let mut board = Linear::new(&rom);
        assert_eq!(board.save.len(), 0x2000);
        for (addr, value) in [(0x200001, 1), (0x200002, 2), (0x204000, 3), (0x20ffff, 4)] {
            assert_eq!(board.read(addr), 0xff);
            let stored = board.write(addr, value);
            assert_eq!(stored.is_some(), addr == 0x200001);
        }
        for (addr, value) in [(0x200001, 1), (0x200002, 2), (0x204000, 3), (0x20ffff, 4)] {
            assert_eq!(board.read(addr), value);
        }
        assert_eq!(board.read(0x210000), 0); // the next bank is ROM again
        board.write_control(0xa130f1, 0);
        assert_eq!(board.read(0x204000), 0);

        rom[0x182..0x18e].copy_from_slice(b" T-119186-00");
        let mut board = Linear::new(&rom);
        board.write(0x3f4000, 5);
        assert_eq!(board.read(0x204000), 5); // Barkley 2 mirrors its RAM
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
