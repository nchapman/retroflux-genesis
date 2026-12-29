//! Cartridge headers and physical board wiring. See NOTICE-Genesis-Plus-GX.md.
use crate::{
    i2c::{Model, Port, Wiring},
    lock_on::{self, LockOn},
    mapper::Open,
    mapper::{Cells, Mapper},
    model::Model as Console,
    svp::{self, Svp},
};
use retroflux_state::{Reader, Writer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum System {
    Eight(Console),
    Genesis,
    Pico,
}

pub(crate) const SSF_SIZE: usize = 0x500000;
/// GX 51348f6 loadrom.h: the largest cartridge.
const MAX_GENESIS: usize = 0xa00000;

pub(crate) fn valid_genesis_size(len: usize) -> bool {
    len.is_multiple_of(2) && (512..=MAX_GENESIS).contains(&len)
}

// Used for names that don't say which console an image is for.
// For missing region information require Z80 startup, VDP control writes
// and evidence of which physical Start/Pause circuit the program uses.
fn eight_bit_startup(rom: &[u8]) -> Option<Console> {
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
        (true, false) => Some(Console::Gear),
        (false, true) => Some(Console::SmsTwo),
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
    /// An explicit request wins, then the file extension, then the contents.
    pub fn resolve(rom: &[u8], requested: &str, extension: &str) -> Result<Self, &'static str> {
        let console = match requested {
            "auto" => match extension {
                "sms" | "bms" => Some(Console::SmsTwo),
                "gg" => Some(Console::Gear),
                "sg" => Some(Console::Sg),
                "md" | "gen" | "smd" | "mdx" | "68k" | "sgd" => None,
                _ => Self::identify(rom)?,
            },
            "sms" => Some(Console::Sms),
            "sms-ii" => Some(Console::SmsTwo),
            "mark-iii" => Some(Console::MarkThree),
            "power-base" => Some(Console::Converter),
            "gg" => Some(Console::Gear),
            "gg-sms" => Some(Console::GearSms),
            "sg-1000" => Some(Console::Sg),
            "sg-1000-ii" => Some(Console::SgTwo),
            "sg-1000-ii-ram" => Some(Console::SgExpanded),
            "genesis" | "pico" => None,
            _ => return Err("unknown Sega system"),
        };
        let Some(console) = console else {
            return if !valid_genesis_size(rom.len()) {
                Err("invalid Genesis cartridge length")
            } else if requested == "pico" || (requested == "auto" && crate::pico::installed(rom)) {
                Ok(Self::Pico)
            } else {
                Ok(Self::Genesis)
            };
        };
        let unit = if console.is_sg() { 0x400 } else { 0x2000 };
        if !(unit..=0x400000).contains(&rom.len()) || !rom.len().is_multiple_of(unit) {
            return Err("invalid 8-bit cartridge length");
        }
        Ok(Self::Eight(console))
    }

    fn identify(rom: &[u8]) -> Result<Option<Console>, &'static str> {
        let md = rom
            .get(0x100..0x110)
            .is_some_and(|s| s.trim_ascii_start().starts_with(b"SEGA"))
            || unnamed_genesis(rom);
        let header = [0x2000, 0x4000, 0x8000]
            .into_iter()
            .filter_map(|end| rom.get(end - 16..end))
            .find(|h| h.starts_with(b"TMR SEGA"));
        match (md, header.map(|h| h[15] >> 4)) {
            (true, None) => Ok(None),
            (false, Some(3 | 4)) => Ok(Some(Console::SmsTwo)),
            (false, Some(5..=7)) => Ok(Some(Console::Gear)),
            (false, None | Some(0)) => eight_bit_startup(rom).map(Some).ok_or(AMBIGUOUS),
            _ => Err(AMBIGUOUS),
        }
    }
}

const AMBIGUOUS: &str = "ambiguous or missing Sega header; select the cartridge system";

// GX 51348f6 md_cart.c: VA20 selects one of two 256 KiB halves. Identify
// compact dumps by the declared CPU span and checksum of both packed halves,
// not a product code. Already expanded images keep their linear layout.
fn split_rom(rom: &[u8]) -> bool {
    rom.len() == 0x80000
        && rom[0x1a0..0x1a8] == [0, 0, 0, 0, 0, 0x13, 0xff, 0xff]
        && word_sum(&rom[0x200..]) == u16::from_be_bytes([rom[0x18e], rom[0x18f]])
}

/// The checksum that headers carry.
pub(crate) fn word_sum(rom: &[u8]) -> u16 {
    rom.as_chunks::<2>()
        .0
        .iter()
        .fold(0, |sum, &word| sum.wrapping_add(u16::from_be_bytes(word)))
}

/// A 48-byte name from the header. GX closes up runs of spaces.
pub(crate) fn title(rom: &[u8], at: usize) -> Vec<u8> {
    let mut name = rom[at..at + 48].to_vec();
    name.dedup_by(|a, b| (*a, *b) == (b' ', b' '));
    name
}

// GX 51348f6 loadrom.c: the 12-byte product field includes the revision.
// Compare complete board IDs, not prefixes or text from the title fields.
// Acclaim separates the revision with a space instead of a dash.
pub(crate) fn product(rom: &[u8]) -> &[u8] {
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

/// What `control` holds: Sega's RAM latch, then the first ROM page that a
/// multi-game cartridge shows.
const LATCH: u8 = 3;

/// Genesis cartridge with optional backup storage. A single parallel byte
/// lane has half as many physical cells as the address span.
pub(crate) struct Linear {
    rom: Box<[u8]>,
    direct_end: usize,
    /// `direct_end` while the ROM starts from its first page.
    first_end: usize,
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
    /// A board that answers instead of everything above.
    pub mapper: Option<Box<Mapper>>,
    /// A device between the board and the console.
    pub lock_on: Option<Box<LockOn>>,
    /// What new save memory holds.
    pub erased: u8,
}

/// GX sram.c: titles outrank product codes, which hacks can change.
pub(crate) fn titled(rom: &[u8], name: &[u8]) -> bool {
    title(rom, 0x150).windows(name.len()).any(|t| t == name)
}

/// What new backup RAM holds. One game needs zeros.
fn erased(rom: &[u8]) -> u8 {
    if titled(rom, b"Sonic 1 Remastered") {
        0
    } else {
        0xff
    }
}

/// The address lines that reach the ROM.
fn mirror(product: &[u8], len: usize) -> usize {
    if product == b"MK-1563" {
        // The lock-on connector, not a ROM mirror, answers above 2 MiB.
        0x3fffff
    } else {
        len.next_power_of_two() - 1
    }
}

impl Linear {
    pub const POWER_BANKS: [u8; 7] = [1, 2, 3, 4, 5, 6, 7];

    pub fn new(rom: &[u8]) -> Self {
        Self::wired(rom, true)
    }

    /// A cartridge's board. What its program does only gives the board away
    /// if it `runs`.
    fn wired(rom: &[u8], runs: bool) -> Self {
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
        let svp = svp::installed(rom).then(|| Box::new(Svp::new(rom)));
        let j_cart = j_cart(product, rom);
        let erased = erased(rom);
        if serial.is_none() && !split && !j_cart && svp.is_none() {
            let mut image = rom.to_vec();
            if let Some((mapper, has_ram)) = Mapper::detect(&mut image, runs) {
                return Self::with_mapper(image, mapper, has_ram, erased);
            }
        }
        // GX 51348f6 sram_init and md_cart_init: a board without a
        // backup declaration can still decode a full 64 KiB RAM bank
        // above ROM. Excluding it needs positive evidence of other wiring.
        let default_sram = rom.len() <= 0x200000
            && serial.is_none()
            && catalog.is_none()
            && !backup
            && !split
            && &rom[0x1b0..0x1b2] != b"FL"
            && !no_sram(product)
            && !titled(rom, b"SONIC & KNUCKLES")
            && !titled(rom, b"SONIC THE HEDGEHOG 2");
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
        if svp.is_some() {
            direct_end = direct_end.min(0x300000);
        }
        if j_cart {
            direct_end = direct_end.min(0x380000);
        }
        Self {
            rom: rom.into(),
            direct_end,
            first_end: direct_end,
            mirror: mirror(product, rom.len()),
            start,
            end,
            shift,
            control: u8::from(
                (start as usize >= rom.len() && !titled(rom, b"SONIC THE HEDGEHOG 3"))
                    || matches!(layout, Layout::EaSram { .. }),
            ),
            layout,
            j_cart,
            repeats: product == b"T-119186" && start as usize >= rom.len(),
            bank: if serial.is_none() && size != 0 && size != 65536 {
                vec![0xff; 65536].into_boxed_slice()
            } else {
                Box::default()
            },
            serial,
            svp,
            banks: (rom.len() == SSF_SIZE).then_some(Self::POWER_BANKS),
            save: vec![erased; size as usize].into_boxed_slice(),
            mapper: None,
            lock_on: None,
            erased,
        }
    }

    fn with_mapper(rom: Vec<u8>, mapper: Mapper, has_ram: bool, erased: u8) -> Self {
        let save = vec![erased; if has_ram { 65536 } else { 0 }];
        Self {
            direct_end: mapper.direct_end(),
            save: save.into_boxed_slice(),
            mapper: Some(Box::new(mapper)),
            erased,
            rom: rom.into_boxed_slice(),
            ..Self::empty()
        }
    }

    /// A cartridge in a lock-on device.
    pub fn with_lock_on(rom: &[u8], lock_on: LockOn) -> Self {
        Self::wired(rom, lock_on.lower_half().is_none()).attach(lock_on)
    }

    fn attach(mut self, lock_on: LockOn) -> Self {
        if let Some(lower) = lock_on.lower_half() {
            // Boards with other parts play alone.
            let simple = self.mapper.is_none() && self.svp.is_none() && self.banks.is_none();
            if !simple || !self.can_start_elsewhere() || self.rom.len() > 0x400000 {
                return self;
            }
            let upper = (lower.len() as u32..0x400000).map(|addr| self.rom_byte(addr));
            self.rom = lower.iter().copied().chain(upper).collect();
            self.mirror = self.rom.len() - 1;
            let own = lower.len();
            self.first_end = if self.serial.is_none() && !self.save.is_empty() {
                own.min((self.start & !0xffff) as usize)
            } else {
                own
            };
        }
        self.lock_on = Some(Box::new(lock_on));
        self.find_direct_end();
        self
    }

    /// Whether a mapper or a lock-on device decodes this address.
    pub fn is_mapped(&self, addr: u32) -> bool {
        (self.mapper.is_some() && matches!(addr, 0..=0x9fffff | 0xa13000..=0xa130ff))
            || self.lock_on.as_ref().is_some_and(|l| l.covers(addr))
    }

    /// Work out how much ROM is always in its usual place.
    fn find_direct_end(&mut self) {
        self.direct_end = if self.lock_on.as_ref().is_some_and(|l| l.covers_start()) {
            0
        } else if let Some(mapper) = &self.mapper {
            mapper.direct_end()
        } else if self.control > LATCH {
            0
        } else {
            self.first_end
        };
    }

    /// Whether a lock-on device takes a write.
    pub fn lock_on_write(&mut self, addr: u32, value: u16, word: bool) -> bool {
        let Some(lock_on) = &mut self.lock_on else {
            return false;
        };
        let taken = lock_on.write(addr, value, word, &mut self.rom);
        self.find_direct_end();
        taken
    }

    /// An error if the board leaves the bus alone. Reads can switch pages.
    pub fn mapped_read(&mut self, addr: u32, word: bool, pad: u16) -> Result<u16, Open> {
        if let Some(lock_on) = &self.lock_on
            && lock_on.covers(addr)
        {
            return Ok(lock_on.read(addr, word));
        }
        let mapper = self.mapper.as_mut().ok_or(Open::Bus)?;
        let mut cells = Cells {
            rom: &mut self.rom,
            ram: &mut self.save,
        };
        let value = mapper.read(addr, word, &mut cells, pad);
        self.find_direct_end();
        value
    }

    pub fn mapped_write(&mut self, addr: u32, value: u16, word: bool) {
        if let Some(mapper) = &mut self.mapper {
            let mut cells = Cells {
                rom: &mut self.rom,
                ram: &mut self.save,
            };
            mapper.write(addr, value, word, &mut cells);
            self.find_direct_end();
        }
    }

    /// What the reset button does to the board.
    pub fn reset(&mut self) {
        if let Some(banks) = &mut self.banks {
            *banks = Self::POWER_BANKS;
        }
        if let Some(svp) = &mut self.svp {
            svp.reset();
        }
        if let Some(lock_on) = &mut self.lock_on {
            lock_on.reset(&mut self.rom);
        }
        if let Some(mapper) = &mut self.mapper {
            mapper.reset();
        } else {
            self.control &= LATCH;
        }
        self.find_direct_end();
    }

    pub fn set_control(&mut self, control: u8) {
        self.control = control;
        self.find_direct_end();
    }

    pub fn encode_mapper(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        self.mapper
            .as_ref()
            .map_or(Ok(()), |mapper| mapper.encode(&self.rom, w))
    }

    pub fn decode_mapper<'a>(
        &self,
        r: &mut Reader<'a>,
    ) -> retroflux_state::Result<Option<(Mapper, &'a [u8])>> {
        self.mapper.as_ref().map(|m| m.decode(r)).transpose()
    }

    pub fn decode_lock_on(
        &self,
        r: &mut Reader<'_>,
    ) -> retroflux_state::Result<Option<lock_on::Device>> {
        self.lock_on.as_ref().map(|l| l.decode(r)).transpose()
    }

    pub fn restore(
        &mut self,
        control: u8,
        mapper: Option<(Mapper, &[u8])>,
        device: Option<lock_on::Device>,
    ) {
        self.control = control;
        if let Some(lock_on) = &mut self.lock_on {
            lock_on.release(&mut self.rom);
        }
        if let Some((mapper, changed)) = mapper {
            mapper.restore_rom(&mut self.rom, changed);
            self.mapper = Some(Box::new(mapper));
        }
        if let (Some(lock_on), Some(device)) = (&mut self.lock_on, device) {
            lock_on.restore(device, &mut self.rom);
        }
        self.find_direct_end();
    }

    /// An empty slot.
    pub fn empty() -> Self {
        Self {
            rom: Box::default(),
            direct_end: 0,
            first_end: 0,
            save: Box::default(),
            ..Self::new(&[0; 0x200])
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
            .map(|svp| svp.decode(r).map(Box::new))
            .transpose()
    }

    #[inline]
    pub fn direct_word(&self, addr: u32) -> Option<u16> {
        let i = addr as usize;
        if i + 1 >= self.direct_end {
            return None;
        }
        self.rom[i..].first_chunk().copied().map(u16::from_be_bytes)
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
        let rom_end = if self.banks.is_some() {
            0
        } else {
            self.rom.len()
        };
        (addr as usize) < rom_end.max(0x400000) || self.cell(addr).is_some()
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(&self, addr: u32) -> retroflux_sdk::Location {
        use crate::diagnostics::location;
        if self.lock_on.as_ref().is_some_and(|l| l.covers(addr)) {
            location("lock-on", addr as usize & 0xfffff)
        } else if let Some(mapper) = &self.mapper {
            mapper.location(addr)
        } else if self.serial_reads(addr) {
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
    // Any other board can have Sega's RAM latch, or start its ROM from another
    // 64 KiB page, as GX default_time_w lets every cartridge do.
    pub fn write_control(&mut self, addr: u32, value: u8) {
        if let Some(banks) = &mut self.banks {
            let window = (addr as usize >> 1) & 7;
            if window != 0 {
                banks[window - 1] = value & 15;
            }
            return;
        }
        match addr & 0xff {
            page @ 0..0x60 if self.can_start_elsewhere() && !self.is_lower_half_replaced() => {
                self.set_control(self.control & LATCH | (page as u8) << 2);
            }
            0x60..=0xf1 => {
                self.control = self.control & !LATCH | value & LATCH;
                if let Some(lock_on) = &mut self.lock_on {
                    lock_on.latch(value);
                }
            }
            _ => (),
        }
    }

    fn is_lower_half_replaced(&self) -> bool {
        self.lock_on
            .as_ref()
            .is_some_and(|l| l.lower_half().is_some())
    }

    fn can_start_elsewhere(&self) -> bool {
        self.svp.is_none()
            && matches!(
                self.layout,
                Layout::Linear | Layout::DefaultSram | Layout::Catalog
            )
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
        let first = self.control >> 2;
        if first != 0 && addr < 0x400000 {
            let page = (addr >> 16) as usize + usize::from(first);
            return Some((page & 0x3f) << 16 | (addr as usize & 0xffff));
        }
        Some(addr as usize & self.mirror)
    }

    pub fn serial_reads(&self, addr: u32) -> bool {
        self.serial.as_ref().is_some_and(|port| port.reads(addr))
    }

    pub fn read(&self, addr: u32) -> u8 {
        if let Some(lock_on) = &self.lock_on
            && lock_on.covers(addr)
        {
            return lock_on.peek(addr);
        }
        if let Some(mapper) = &self.mapper {
            return mapper.peek(addr, &self.rom, &self.save).unwrap_or(0xff);
        }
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
        self.rom_byte(addr)
    }

    fn rom_byte(&self, addr: u32) -> u8 {
        self.rom_offset(addr)
            .map_or(0xff, |i| match self.rom.get(i) {
                Some(&byte) => byte,
                // GX pads the ROM only as far as its address lines reach.
                None if i > self.mirror => 0,
                None => 0xff,
            })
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
        assert!(System::resolve(&rom, "auto", "").is_err());
        rom[0x66..0x69].copy_from_slice(&[0xc3, 0, 2]);
        rom[0x200..0x204].copy_from_slice(&[0xf5, 0xf1, 0xed, 0x45]);
        assert_eq!(
            System::resolve(&rom, "auto", ""),
            Ok(System::Eight(Console::SmsTwo))
        );
        assert_eq!(
            System::resolve(&rom, "gg", ""),
            Ok(System::Eight(Console::Gear))
        );
        rom[0x67..0x69].fill(0xff);
        assert!(System::resolve(&rom, "auto", "").is_err());
    }

    #[test]
    fn file_names_choose_between_consoles_with_similar_cartridges() {
        let rom = vec![0; 32768];
        for (extension, console) in [
            ("sg", Console::Sg),
            ("sms", Console::SmsTwo),
            ("gg", Console::Gear),
        ] {
            assert_eq!(
                System::resolve(&rom, "auto", extension),
                Ok(System::Eight(console))
            );
        }
        assert_eq!(System::resolve(&rom, "auto", "md"), Ok(System::Genesis));
        assert_eq!(
            System::resolve(&rom, "sg-1000", "sms"),
            Ok(System::Eight(Console::Sg))
        );
        assert_eq!(
            System::resolve(&rom, "mark-iii", "sms"),
            Ok(System::Eight(Console::MarkThree))
        );
        assert_eq!(
            System::resolve(&rom, "power-base", "sms"),
            Ok(System::Eight(Console::Converter))
        );
    }

    #[test]
    fn handheld_start_poll_disambiguates_unspecified_region() {
        let mut rom = vec![0; 32768];
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[..5].copy_from_slice(&[0xed, 0x56, 0xf3, 0xd3, 0xbf]);
        assert!(System::resolve(&rom, "auto", "").is_err());
        rom[0x210..0x215].copy_from_slice(&[0xdb, 0, 0xe6, 0x80, 0x20]);
        assert_eq!(
            System::resolve(&rom, "auto", ""),
            Ok(System::Eight(Console::Gear))
        );
        rom[0x7fff] = 0x40;
        assert_eq!(
            System::resolve(&rom, "auto", ""),
            Ok(System::Eight(Console::SmsTwo))
        );
    }

    #[test]
    fn header_is_bounded_and_ambiguity_requires_explicit_selection() {
        let mut rom = vec![0; 32768];
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[0x7fff] = 0x60;
        assert!(System::resolve(&rom[..32767], "auto", "").is_err());
        assert_eq!(
            System::resolve(&rom, "auto", ""),
            Ok(System::Eight(Console::Gear))
        );
        rom[256..260].copy_from_slice(b"SEGA");
        assert!(System::resolve(&rom, "auto", "").is_err());
        assert_eq!(
            System::resolve(&rom, "sms", ""),
            Ok(System::Eight(Console::Sms))
        );
    }

    #[test]
    fn blank_console_field_requires_a_consistent_genesis_header() {
        let mut rom = vec![0; 32768];
        rom[0x100..0x110].fill(b' ');
        rom[0x110..0x113].copy_from_slice(b"(C)");
        rom[0x180..0x183].copy_from_slice(b"GM ");
        rom[0x1a4..0x1a8].copy_from_slice(&0x7fffu32.to_be_bytes());
        rom[0x1a8..0x1b0].copy_from_slice(&[0, 255, 0, 0, 0, 255, 255, 255]);
        assert_eq!(System::resolve(&rom, "auto", ""), Ok(System::Genesis));
        assert!(System::resolve(&rom[..0x1a5], "auto", "").is_err());
        rom[0x1a7] = 0;
        assert!(System::resolve(&rom, "auto", "").is_err());
        rom[0x1a7] = 255;
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[0x7fff] = 0x40;
        assert!(System::resolve(&rom, "auto", "").is_err());
        assert_eq!(
            System::resolve(&rom, "sms", ""),
            Ok(System::Eight(Console::Sms))
        );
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
