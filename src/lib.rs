//! SG-1000, Master System, Game Gear, Genesis, Sega CD and Pico native SDK
//! adapter.
#![forbid(unsafe_code)]
// The entire expression (including any work needed to compute the amount)
// disappears from normal and timing builds.
macro_rules! count {
    ($field:ident) => {
        count!($field, 1)
    };
    ($field:ident, $amount:expr) => {
        #[cfg(feature = "profile")]
        crate::profile::WORK.with(|work| work.$field.set(work.$field.get() + $amount))
    };
}
// Keep the device records and their fixed-width wire order together.
macro_rules! record {
    ($(#[$outer:meta])* $vis:vis $name:ident {
        $($(#[$meta:meta])* $field_vis:vis $field:ident: $ty:ty),+ $(,)?
    }) => {
        $(#[$outer])*
        $vis struct $name { $( $(#[$meta])* $field_vis $field: $ty, )+ }

        impl State for $name {
            const SIZE: usize = 0 $(+ <$ty>::SIZE)+;

            fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
                $(w.write(&self.$field)?;)+
                Ok(())
            }

            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                let value = Self { $($field: r.read()?,)+ };
                if !value.valid() {
                    return Err(Error::new(r.position(), Kind::Invariant(stringify!($name))));
                }
                Ok(value)
            }
        }
    };
}
mod accessory;
mod cartridge;
mod catalog;
mod controller;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod disc;
mod disc_menu;
mod genesis;
mod gun;
mod host;
mod i2c;
mod lock_on;
mod m68k;
mod machine;
mod mapper;
mod mcd;
mod media;
mod microwire;
mod mode4;
mod mode5;
mod model;
mod pad;
mod pico;
#[cfg(feature = "profile")]
pub mod profile;
mod region;
mod reset;
mod sega8;
mod sms;
mod sound;
mod svp;
#[cfg(test)]
mod tests;
mod timing;
mod ym2413;
mod ym2612;
mod z80;

use cartridge::System;
use catalog::Kit;
use disc::{Disc, Shelf};
use genesis::Genesis;
use host::Host;
use machine::{HEIGHT, Machine, WIDTH};
use region::Region;
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, CoreOption, Device, Emulator, Firmware,
    FirmwareRequirement, FrameContext, Geometry, InputDescriptor, PathContent, Pixels, Step,
    StereoSample,
};
use retroflux_state::{Reader, Writer};
use sms::Sms;
use std::{cell::Cell, path::Path};
use timing::{Locale, Timing};

/// Zeroed memory that never passes through the stack.
fn boxed<T: Clone + Default, const N: usize>() -> Box<[T; N]> {
    let cells = vec![T::default(); N].into_boxed_slice();
    cells
        .try_into()
        .unwrap_or_else(|_| unreachable!("the vector has N cells"))
}
const SYSTEM: &str = "retroflux_genesis_system";
const PAD: &str = "retroflux_genesis_pad";
const REGION: &str = "retroflux_genesis_region";
const VIDEO: &str = "retroflux_genesis_video";
const SMS_FM: &str = "retroflux_genesis_sms_fm";
const AUDIO_FILTER: &str = "retroflux_genesis_audio_filter";
const LOCK_ON: &str = "retroflux_genesis_lock_on";
const DISC: &str = "retroflux_genesis_disc";
const HEADER: usize = 8 + 2 + 32 + 1;
const DIGEST: usize = 32;
/// The version of states that end with a cryptographic hash.
const STATE: u16 = 2;
/// The version of states that end with a CRC. A Sega CD has so much memory
/// that hashing it takes longer than running it for a frame.
const QUICK_STATE: u16 = 3;
/// Marks a state whose digest gave up room to a Master System controller.
const PLUGGED: u8 = 0x80;

/// Joypad B reverses the no-content diagnostic bar.
pub const REVERSE: Control = Control {
    device: Device::Joypad,
    index: 0,
    id: 0,
};

enum Hardware {
    Fixture(Machine),
    Eight(Box<Sms>),
    Sixteen(Box<Genesis>),
}

/// One loaded cartridge or the no-content SDK diagnostic fixture.
pub struct Core {
    hardware: Hardware,
    image: [u8; 32],
    // Host negotiation is not guest state. Reset and restore must retain
    // this mode until the next frame can call configure.
    configured: AvInfo,
    audio: Vec<[i16; 2]>,
    disc_menu: disc_menu::Menu,
}

/// What tells whether a state of this version is damaged.
fn check(version: u16, body: &[u8]) -> [u8; DIGEST] {
    if version != QUICK_STATE {
        return *blake3::hash(body).as_bytes();
    }
    let mut check = [0; DIGEST];
    check[..4].copy_from_slice(&crc32fast::hash(body).to_le_bytes());
    check
}

const fn bios(region: Region) -> FirmwareRequirement {
    FirmwareRequirement {
        name: mcd::bios_name(region),
        size: mcd::BIOS_BYTES,
        required: false,
    }
}

impl Hardware {
    fn timing(&self) -> Timing {
        match self {
            Self::Fixture(_) => Timing::default(),
            Self::Eight(m) => m.bus.video.timing,
            Self::Sixteen(m) => m.bus.video.timing,
        }
    }

    fn profile(&self) -> u8 {
        let plugged = if self.plugged() { PLUGGED } else { 0 };
        self.wiring() | self.timing().tag() | plugged
    }

    /// Whether the ports hold what no older state could.
    fn plugged(&self) -> bool {
        matches!(self, Self::Eight(m) if m.bus.plugs.any())
    }

    /// How much of the digest a state has. The size of states can't change
    /// with the controllers.
    fn digest(&self) -> usize {
        if self.plugged() {
            DIGEST - 2 * controller::Plugs::SMALL
        } else {
            DIGEST
        }
    }

    /// Which states this console makes.
    fn state_version(&self) -> u16 {
        match self {
            Self::Sixteen(m) if m.bus.mcd.is_some() => QUICK_STATE,
            _ => STATE,
        }
    }

    fn wiring(&self) -> u8 {
        match self {
            Self::Fixture(_) => 0,
            // Old snapshots of these images encoded different board wiring.
            Self::Eight(m) if m.bus.board.special_board() => 27,
            Self::Eight(m) if m.bus.board.serial.is_some() => 9,
            Self::Eight(m) if m.bus.board.codemasters => {
                7 + u8::from(m.bus.video.model().is_gear())
            }
            Self::Eight(m) if m.bus.video.model().is_gear() => 2,
            Self::Eight(_) => 1,
            Self::Sixteen(m) if m.bus.pico.is_some() => 22,
            Self::Sixteen(m) if m.bus.board.mapper.is_some() => {
                let [first, second] = m.pad_types().map(u8::from);
                28 + first + 2 * second
            }
            // Retain v2 tags for uniform wiring; bind mixed profiles to port order.
            Self::Sixteen(m) => {
                if m.bus.mcd.is_some() {
                    let [first, second] = m.pad_types().map(u8::from);
                    return 23 + first + 2 * second;
                }
                let pads = match m.pad_types() {
                    [false, false] => 3,
                    [true, true] => 4,
                    [true, false] => 5,
                    [false, true] => 6,
                };
                // The old linear mapping had the same snapshot size but a
                // different power-on latch and no RAM mirrors or upper ROM remap.
                if m.bus.board.ea_sram() {
                    pads + 7
                } else if m.bus.board.default_sram() {
                    // Old snapshots mapped only ROM at $200000.
                    pads + 11
                } else if m.bus.board.catalog() {
                    // Undeclared SRAM and the lock-on connector were ROM mirrors.
                    pads + 15
                } else {
                    pads
                }
            }
        }
    }

    fn mode(&self) -> AvInfo {
        let (w, h) = match self {
            Hardware::Fixture(_) => {
                return AvInfo {
                    geometry: Geometry {
                        width: WIDTH as u32,
                        height: HEIGHT as u32,
                        aspect_ratio: None,
                    },
                    frames_per_second: 60.,
                    sample_rate_hz: 48000.,
                };
            }
            Hardware::Eight(m) if m.bus.video.model().is_gear() => (160, 144),
            Hardware::Eight(m) => (256, m.bus.video.output_height()),
            Hardware::Sixteen(md) => (md.bus.video.width(), md.bus.video.height()),
        };
        let handheld = matches!(self, Hardware::Eight(m) if m.bus.video.model().handheld());
        let ratio = if handheld {
            1.2 * w as f64 / h as f64
        } else {
            self.timing().pixel_aspect(if w == 320 { 8 } else { 10 }) * w as f64 / h as f64
        };
        let timing = self.timing();
        AvInfo {
            geometry: Geometry {
                width: w as u32,
                height: h as u32,
                aspect_ratio: Some(ratio as f32),
            },
            frames_per_second: timing.frames_per_second(),
            sample_rate_hz: 44100.,
        }
    }
}

/// Options that only apply when a machine is built.
struct Startup<'a> {
    system: &'a str,
    pad: &'a str,
    /// Unless the game decides.
    region: Option<Region>,
    /// 313 lines at 50 Hz, unless the region decides.
    fifty: Option<bool>,
    sms_fm: Option<bool>,
    low_pass: bool,
    lock_on: &'a str,
    disc_menu: &'a str,
}

impl<'a> Startup<'a> {
    fn new(options: &[(&str, &'a str)]) -> Result<Self, CoreError> {
        let mut startup = Self {
            system: "auto",
            pad: "auto",
            region: None,
            fifty: None,
            sms_fm: None,
            low_pass: true,
            lock_on: "disabled",
            disc_menu: "status",
        };
        for &(key, value) in options {
            if !Core::OPTIONS
                .iter()
                .any(|opt| opt.key == key && opt.values.contains(&value))
            {
                return Err("invalid Sega startup option".into());
            }
            match key {
                SYSTEM => startup.system = value,
                PAD => startup.pad = value,
                REGION => {
                    startup.region = match value {
                        "usa" => Some(Region::America),
                        "japan" => Some(Region::Japan),
                        "europe" => Some(Region::Europe),
                        _ => None,
                    }
                }
                VIDEO => startup.fifty = (value != "auto").then_some(value == "50hz"),
                SMS_FM => startup.sms_fm = (value != "auto").then_some(value == "enabled"),
                AUDIO_FILTER => startup.low_pass = value == "low-pass",
                LOCK_ON => startup.lock_on = value,
                DISC => startup.disc_menu = value,
                _ => return Err("unknown Sega option".into()),
            }
        }
        Ok(startup)
    }

    /// Whether to connect six-button pads to a game with this header.
    fn six(&self, header: &[u8]) -> bool {
        match self.pad {
            "auto" => header[0x190..0x1a0].contains(&b'6'),
            pad => pad == "6-button",
        }
    }

    /// A console with a cartridge and what the player has for it, and a hash
    /// of them all.
    fn cartridge(
        &self,
        rom: &[u8],
        path: Option<&Path>,
        locale: Locale,
        firmware: Option<&Firmware<'_>>,
    ) -> Result<(Genesis, [u8; 32]), CoreError> {
        let six = self.six(rom);
        let mut image = blake3::Hasher::new();
        image.update(rom);
        if mcd::is_bios(rom) {
            let console = Genesis::sega_cd(&mcd::cartridge_bios(rom), Disc::none(), locale, six);
            return Ok((console, *image.finalize().as_bytes()));
        }
        let file = |name: &str| firmware?.get(name);
        let lock_on = lock_on::LockOn::choose(self.lock_on, file)?;
        if let Some(device) = &lock_on {
            device.identify(&mut image);
        }
        let mut console = Genesis::with_lock_on(rom, lock_on, locale, six);
        // Without its BIOS, a unit is no use.
        if rom.len() <= mcd::LARGEST_PARTNER
            && let Some(bios) = file(mcd::bios_name(locale.region))
            && let Some((mut disc, shelf)) = disc_for(rom, path)
        {
            image.update(bios);
            identify_disc(&mut image, &mut disc);
            console.attach_cd(bios, disc);
            console.stock(shelf);
        }
        Ok((console, *image.finalize().as_bytes()))
    }

    fn console(&self, mut console: Genesis) -> Hardware {
        if self.low_pass {
            console.enable_low_pass();
        }
        Hardware::Sixteen(Box::new(console))
    }
}

/// What to put in a Sega CD below a cartridge, if it uses one.
fn disc_for(rom: &[u8], path: Option<&Path>) -> Option<(Disc, Shelf)> {
    let beside = |extensions: &[&str]| Disc::beside(path?, extensions);
    let wanted = mcd::wanted_by(rom);
    let disc = beside(&["cue", "chd"]).filter(|(disc, _)| wanted || !disc.looped);
    if wanted {
        disc.or_else(|| beside(&["iso"]))
            .or_else(|| Some((Disc::none(), Shelf::default())))
    } else {
        disc
    }
}

/// Add a disc to a hash. The same one can be stored in several ways.
fn identify_disc(image: &mut blake3::Hasher, disc: &mut Disc) {
    image.update(&disc.header());
    for track in disc.tracks() {
        image.update(&track.start.to_le_bytes());
        image.update(&track.end.to_le_bytes());
    }
}

/// Copy between memory and the host's save RAM, which are the same size.
fn load_cells(memory: &mut [u8], cells: &[Cell<u8>]) {
    for (byte, cell) in memory.iter_mut().zip(cells) {
        *byte = cell.get();
    }
}

fn store_cells(cells: &[Cell<u8>], memory: &[u8]) {
    for (cell, &byte) in cells.iter().zip(memory) {
        cell.set(byte);
    }
}

impl Core {
    fn new(hardware: Hardware, image: [u8; 32], startup: &Startup<'_>) -> Self {
        Self {
            configured: hardware.mode(),
            hardware,
            image,
            audio: Vec::with_capacity(960),
            disc_menu: disc_menu::Menu::new(startup.disc_menu),
        }
    }

    fn build_cd(
        (mut disc, shelf): (Disc, Shelf),
        options: &[(&str, &str)],
        firmware: &Firmware<'_>,
    ) -> Result<Self, CoreError> {
        let startup = Startup::new(options)?;
        let header = disc.header();
        let region = startup.region.unwrap_or(Region::of_disc(&header));
        let name = mcd::bios_name(region);
        let bios = firmware
            .get(name)
            .ok_or_else(|| format!("this Sega CD game needs the BIOS file {name}"))?;
        let mut image = blake3::Hasher::new();
        image.update(bios);
        identify_disc(&mut image, &mut disc);
        let image = *image.finalize().as_bytes();
        let locale = Locale::new(region, startup.fifty);
        let mut console = Genesis::sega_cd(bios, disc, locale, startup.six(&header));
        console.stock(shelf);
        Ok(Self::new(startup.console(console), image, &startup))
    }

    /// `image` pairs a dump with where it is, if known.
    fn build(
        image: Option<(&[u8], Option<&Path>)>,
        options: &[(&str, &str)],
        firmware: Option<&Firmware<'_>>,
    ) -> Result<Self, CoreError> {
        let startup = Startup::new(options)?;
        let system = startup.system;
        let (hardware, image) = match image {
            None => (Hardware::Fixture(Machine::default()), [0; 32]),
            Some((bytes, path)) => {
                let extension = &media::extension(path);
                let decoded = media::decode(bytes, system, extension);
                let rom = decoded.as_ref();
                let mut image = *blake3::hash(rom).as_bytes();
                let hw = match System::resolve(rom, system, extension)? {
                    System::Eight(model) => {
                        let kit = Kit::for_image(
                            rom,
                            model,
                            system != "auto",
                            startup.region,
                            startup.fifty,
                            startup.sms_fm,
                        );
                        Hardware::Eight(Box::new(Sms::new(rom, kit)))
                    }
                    System::Genesis => {
                        let region = startup.region.unwrap_or(Region::of_cartridge(rom));
                        let locale = Locale::new(region, startup.fifty);
                        let console;
                        (console, image) = startup.cartridge(rom, path, locale, firmware)?;
                        startup.console(console)
                    }
                    System::Pico => {
                        let region = startup.region.unwrap_or_else(|| pico::region(rom));
                        let locale = Locale::new(region, startup.fifty);
                        startup.console(Genesis::pico(rom, locale))
                    }
                };
                (hw, image)
            }
        };
        Ok(Self::new(hardware, image, &startup))
    }
}

impl Core {
    fn load_bytes(
        content: Content<'_>,
        options: &[(&str, &str)],
        firmware: Option<&Firmware<'_>>,
    ) -> Result<Self, CoreError> {
        let image = match content {
            Content::None => None,
            Content::Bytes(bytes) => Some((bytes, None)),
        };
        Self::build(image, options, firmware)
    }
}

impl Emulator for Core {
    const INFO: CoreInfo = CoreInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        extensions: &[
            "sg", "sms", "bms", "gg", "md", "gen", "bin", "smd", "mdx", "68k", "sgd", "chd", "cue",
            "iso", "m3u",
        ],
        supports_no_content: true,
    };
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &host::DESCRIPTORS;
    fn joypad_subclasses(&self) -> &'static [&'static str] {
        let ports = match &self.hardware {
            Hardware::Fixture(_) => false,
            Hardware::Eight(m) => m.has_ports(),
            Hardware::Sixteen(m) => m.bus.pico.is_none(),
        };
        if ports { &controller::NAMES } else { &[] }
    }
    fn set_joypad_subclass(&mut self, port: u32, subclass: Option<u8>) {
        let device = subclass.and_then(controller::Device::numbered);
        match &mut self.hardware {
            Hardware::Fixture(_) => (),
            Hardware::Eight(m) => m.connect(port as usize, device),
            Hardware::Sixteen(m) => m.connect(port as usize, device),
        }
    }
    const OPTIONS: &'static [CoreOption] = &[
        CoreOption {
            key: SYSTEM,
            description: "Cartridge system",
            default: "auto",
            values: &[
                "auto",
                "sms",
                "gg",
                "genesis",
                "sg-1000",
                "sg-1000-ii",
                "sg-1000-ii-ram",
                "gg-sms",
                "sms-ii",
                "pico",
                "mark-iii",
                "power-base",
            ],
        },
        CoreOption {
            key: REGION,
            description: "Console region",
            default: "auto",
            values: &["auto", "usa", "japan", "europe"],
        },
        CoreOption {
            key: VIDEO,
            description: "Frame rate",
            default: "auto",
            values: &["auto", "60hz", "50hz"],
        },
        CoreOption {
            key: SMS_FM,
            description: "Master System FM sound",
            default: "auto",
            values: &["auto", "enabled", "disabled"],
        },
        CoreOption {
            key: PAD,
            description: "Genesis controller",
            default: "auto",
            values: &["auto", "3-button", "6-button"],
        },
        CoreOption {
            key: AUDIO_FILTER,
            description: "Genesis audio filter (Model 1)",
            default: "low-pass",
            values: &["low-pass", "disabled"],
        },
        CoreOption {
            key: LOCK_ON,
            description: "Genesis lock-on device",
            default: "disabled",
            values: lock_on::CHOICES,
        },
        CoreOption {
            key: DISC,
            description: "Sega CD disc",
            default: "status",
            values: disc_menu::CHOICES,
        },
    ];
    /// Only a disc from the same region, or a lock-on device, needs each file.
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        bios(Region::America),
        bios(Region::Japan),
        bios(Region::Europe),
        lock_on::GENIE,
        lock_on::REPLAY,
        lock_on::PRO_REPLAY,
        lock_on::KNUCKLES,
        lock_on::KNUCKLES_CHIP,
    ];
    // Consoles are told apart by file name, and discs refer to other files.
    const NEED_FULLPATH: bool = true;
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] =
        &[SYSTEM, PAD, REGION, VIDEO, SMS_FM, AUDIO_FILTER, LOCK_ON];
    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Self::load_configured(content, &[])
    }
    fn load_path(
        content: PathContent,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        let path = media::path(&content.file);
        let extension = media::extension(path.as_deref());
        if let Some(discs) = Disc::load(&content.file, path.as_deref(), &extension)? {
            return Self::build_cd(discs, options, &firmware);
        }
        let image = media::read(content)?;
        Self::build(Some((&image, path.as_deref())), options, Some(&firmware))
    }
    fn load_with_firmware(
        content: Content<'_>,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        Self::load_bytes(content, options, Some(&firmware))
    }
    fn load_configured(content: Content<'_>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        Self::load_bytes(content, options, None)
    }
    fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        if key != DISC {
            return Err("this option needs a restart".into());
        }
        let unit = match &mut self.hardware {
            Hardware::Sixteen(m) => m.bus.mcd.as_deref_mut(),
            _ => None,
        };
        self.disc_menu.select(unit, value);
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        self.configured
    }
    fn system_ram(&self) -> &[u8] {
        match &self.hardware {
            Hardware::Fixture(_) => &[],
            Hardware::Eight(m) => &m.bus.board.ram[..m.bus.video.model().work_ram()],
            Hardware::Sixteen(m) => &m.bus.ram[..],
        }
    }
    fn save_ram_bytes(&self) -> usize {
        match &self.hardware {
            Hardware::Fixture(_) => 0,
            Hardware::Eight(m) => m.bus.board.save.len(),
            Hardware::Sixteen(m) => m.save_sizes().iter().sum(),
        }
    }
    fn init_save_ram(&self, bytes: &mut [u8]) {
        match &self.hardware {
            Hardware::Sixteen(m) => {
                let (cartridge, unit) = bytes.split_at_mut(m.save_sizes()[0]);
                cartridge.fill(m.bus.board.erased);
                if !unit.is_empty() {
                    mcd::format_save(unit);
                }
            }
            _ => bytes.fill(0xff),
        }
    }
    fn state_bytes(&self) -> usize {
        HEADER
            + self.hardware.digest()
            + match &self.hardware {
                Hardware::Fixture(_) => return 1,
                Hardware::Eight(m) => m.state_bytes(),
                Hardware::Sixteen(m) => m.state_bytes(),
            }
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        if bytes.len() != self.state_bytes() {
            return Err("wrong state length".into());
        }
        if let Hardware::Fixture(m) = &self.hardware {
            bytes[0] = m.column;
            return Ok(());
        }
        let (body, hash) = bytes.split_at_mut(bytes.len() - self.hardware.digest());
        let mut w = Writer::new(&mut *body);
        w.bytes(b"RFLXSEGA")?;
        let version = self.hardware.state_version();
        w.version(version)?;
        w.bytes(&self.image)?;
        w.write(&self.hardware.profile())?;
        match &self.hardware {
            Hardware::Eight(m) => m.encode(&mut w)?,
            Hardware::Sixteen(m) => m.encode(&mut w)?,
            Hardware::Fixture(_) => unreachable!(),
        }
        w.finish()?;
        hash.copy_from_slice(&check(version, body)[..hash.len()]);
        Ok(())
    }
    // Both machines consume and validate the entire reader before committing.
    const ATOMIC_RESTORE: bool = true;
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes.len() != self.state_bytes() {
            return Err("wrong state length".into());
        }
        if let Hardware::Fixture(m) = &mut self.hardware {
            if usize::from(bytes[0]) >= WIDTH {
                return Err("invalid column".into());
            }
            m.column = bytes[0];
            return Ok(());
        }
        let (body, hash) = bytes.split_at(bytes.len() - self.hardware.digest());
        let mut r = Reader::new(body);
        if r.bytes(8)? != b"RFLXSEGA" {
            return Err("not a Sega state".into());
        }
        // Sega CD states from before they had their own version still load.
        let version: u16 = r.read()?;
        if version != STATE && version != self.hardware.state_version() {
            return Err("this state has an unknown version".into());
        }
        if hash != &check(version, body)[..hash.len()] {
            return Err("damaged snapshot".into());
        }
        if r.bytes(32)? != self.image || r.read::<u8>()? != self.hardware.profile() {
            return Err("wrong cartridge or profile".into());
        }
        match &mut self.hardware {
            Hardware::Eight(m) => m.restore(r),
            Hardware::Sixteen(m) => m.restore(r),
            Hardware::Fixture(_) => unreachable!(),
        }
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if let Some(message) = self.disc_menu.notice.take() {
            frame.message(&message, 180);
        }
        if let Hardware::Fixture(m) = &mut self.hardware {
            frame.present(Pixels::Rgb565(&m.step(frame.input(0, REVERSE) != 0)));
            let samples: [_; 800] = std::array::from_fn(|i| {
                let left = if i % 100 < 50 { 2048 } else { -2048 };
                StereoSample { left, right: -left }
            });
            frame.write_audio(&samples)?;
            return Ok(Step::Continue);
        }
        match &mut self.hardware {
            Hardware::Eight(m) => {
                frame.copy_save_ram_into(&mut m.bus.board.save)?;
                m.bus.plugs.update(|player| Host::read(frame, player));
                let [second, _] = m.bus.plugs.players();
                let pads = [0, second].map(|player| host::pad(frame, player));
                m.frame(pads, Host::read(frame, 0), &mut self.audio);
                frame.copy_save_ram_from(&m.bus.board.save)?;
            }
            Hardware::Sixteen(m) => {
                let [first, second, third, fourth] = m.players();
                m.bus.plugs.update(|player| Host::read(frame, player));
                m.aim([second, second + 1].map(|player| host::aim(frame, player)));
                if m.bus.pico.is_some() {
                    m.draw(host::tablet(frame));
                }
                let pads = [first, second, third, fourth].map(|p| host::pad(frame, p));
                let sizes = m.save_sizes();
                if frame.save_ram().len() != sizes[0] + sizes[1] {
                    return Err("save memory has the wrong size".into());
                }
                let (cartridge, unit) = frame.save_ram().split_at(sizes[0]);
                let cells = [cartridge, unit];
                for (memory, cells) in m.save_ram_mut().into_iter().zip(cells) {
                    load_cells(memory, cells);
                }
                m.frame(pads, &mut self.audio);
                // Copying half a megabyte takes a while.
                for (memory, cells) in m.take_unsaved().into_iter().zip(cells) {
                    if let Some(memory) = memory {
                        store_cells(cells, memory);
                    }
                }
            }
            Hardware::Fixture(_) => unreachable!(),
        }
        let mode = self.hardware.mode();
        if mode != self.configured {
            if !frame.configure(mode) {
                return Err("host rejected Sega video mode".into());
            }
            self.configured = mode;
        }
        let pixels = match &self.hardware {
            Hardware::Eight(m) => m.bus.video.pixels(),
            Hardware::Sixteen(m) => m.bus.video.pixels(),
            Hardware::Fixture(_) => unreachable!(),
        };
        let g = mode.geometry;
        frame.present_rgb565(pixels, g.width, g.height, g.width as usize)?;
        frame.write_audio_pairs(&self.audio)?;
        Ok(Step::Continue)
    }
    fn reset(&mut self) {
        match &mut self.hardware {
            Hardware::Fixture(m) => *m = Machine::default(),
            Hardware::Eight(m) => m.reset(),
            Hardware::Sixteen(m) => m.reset(),
        }
    }
}
