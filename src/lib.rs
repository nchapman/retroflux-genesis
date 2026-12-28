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
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod disc;
mod genesis;
mod gun;
mod i2c;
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

use accessory::Host;
use cartridge::System;
use catalog::Kit;
use disc::Disc;
use genesis::Genesis;
use gun::Aim;
use machine::{HEIGHT, Machine, WIDTH};
use pico::Tablet;
use region::Region;
use retroflux_sdk::{
    AvInfo, Button, Content, Control, CoreError, CoreInfo, CoreOption, Device, Emulator, Firmware,
    FirmwareRequirement, FrameContext, Geometry, InputDescriptor, Joypad, PathContent, Pixels,
    Step, StereoSample,
};
use retroflux_state::{Reader, Writer};
use sms::Sms;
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
const HEADER: usize = 8 + 2 + 32 + 1;
const DIGEST: usize = 32;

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
}

// Bit order follows the guest pad lines. Labels are static across loads.
const BUTTONS: [(Button, &str); 12] = {
    use Button::*;
    [
        (Up, "Up"),
        (Down, "Down"),
        (Left, "Left"),
        (Right, "Right"),
        (B, "B / 1"),
        (A, "C / 2"),
        (Y, "A"),
        (Start, "Start / Pause"),
        (R, "Z"),
        (X, "Y"),
        (L, "X"),
        (Select, "Mode"),
    ]
};

// libretro light gun controls: aux A, trigger, aux B and Start in the order
// `Aim::buttons` packs them, then the axes and the off-screen flag.
const GUN_BUTTONS: [(u32, &str); 4] = [
    (3, "Gun B"),
    (2, "Gun trigger"),
    (4, "Gun C"),
    (6, "Gun start"),
];
const GUN_X: u32 = 13;
const GUN_Y: u32 = 14;
const GUN_OFF_SCREEN: u32 = 15;
const STICK: [Control; 2] = [
    Control {
        device: Device::Analog,
        index: 0,
        id: 0,
    },
    Control {
        device: Device::Analog,
        index: 0,
        id: 1,
    },
];
// The pen's position and what presses it, then the other tablet controls.
const TABLET: [(Control, &str); 7] = [
    (host(Device::Pointer, 0), "Pico pen X"),
    (host(Device::Pointer, 1), "Pico pen Y"),
    (host(Device::Pointer, 2), "Pico pen"),
    (host(Device::Mouse, 2), "Pico pen"),
    (host(Device::Mouse, 3), "Pico red button"),
    (host(Device::Mouse, 4), "Pico previous page"),
    (host(Device::Mouse, 5), "Pico next page"),
];
const PORTS: usize = 4;

const fn host(device: Device, id: u32) -> Control {
    Control {
        device,
        index: 0,
        id,
    }
}

const fn gun(id: u32) -> Control {
    Control {
        device: Device::LightGun,
        index: 0,
        id,
    }
}

fn aim(frame: &FrameContext<'_>, port: u32) -> Aim {
    let read = |id| frame.input(port, gun(id));
    Aim {
        at: (read(GUN_OFF_SCREEN) == 0).then(|| [read(GUN_X), read(GUN_Y)]),
        buttons: GUN_BUTTONS
            .into_iter()
            .enumerate()
            .fold(0, |bits, (i, (id, _))| {
                bits | (u8::from(read(id) != 0) << i)
            }),
    }
}

/// The Pico pen follows the host's pointer. A pad can also press its buttons
/// and turn the pages.
fn tablet(frame: &FrameContext<'_>, pad: u16) -> Tablet {
    let read = |control| frame.input(0, control);
    let mouse = |id: usize| read(TABLET[id].0) != 0;
    let pressed = |button: u32| pad >> button & 1 != 0;
    Tablet {
        at: [read(TABLET[0].0), read(TABLET[1].0)],
        buttons: Tablet::buttons(
            pad as u8,
            mouse(4) || pressed(5),
            mouse(2) || mouse(3) || pressed(6),
        ),
        turn: [mouse(5), mouse(6)],
        hold: [pressed(10), pressed(8)],
    }
}

const fn bios(region: Region) -> FirmwareRequirement {
    FirmwareRequirement {
        name: mcd::bios_name(region),
        size: mcd::BIOS_BYTES,
        required: false,
    }
}

fn buttons(pad: Joypad) -> u16 {
    BUTTONS
        .into_iter()
        .enumerate()
        .fold(0, |bits, (i, (b, _))| {
            bits | (u16::from(pad.pressed(b)) << i)
        })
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
        self.wiring() | self.timing().tag()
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

    fn console(&self, mut console: Genesis) -> Hardware {
        if self.low_pass {
            console.enable_low_pass();
        }
        Hardware::Sixteen(Box::new(console))
    }
}

impl Core {
    fn new(hardware: Hardware, image: [u8; 32]) -> Self {
        Self {
            configured: hardware.mode(),
            hardware,
            image,
            audio: Vec::with_capacity(960),
        }
    }

    fn build_cd(
        mut disc: Disc,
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
        // The same disc can be stored in several ways.
        let mut image = blake3::Hasher::new();
        image.update(bios);
        image.update(&header);
        for track in disc.tracks() {
            image.update(&track.start.to_le_bytes());
            image.update(&track.end.to_le_bytes());
        }
        let image = *image.finalize().as_bytes();
        let locale = Locale::new(region, startup.fifty);
        let console = Genesis::sega_cd(bios, disc, locale, startup.six(&header));
        Ok(Self::new(startup.console(console), image))
    }

    /// `image` pairs a dump with its lowercase file extension, if known.
    fn build(image: Option<(&[u8], &str)>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        let startup = Startup::new(options)?;
        let system = startup.system;
        let (hardware, image) = match image {
            None => (Hardware::Fixture(Machine::default()), [0; 32]),
            Some((bytes, extension)) => {
                let decoded = media::decode(bytes, system, extension);
                let rom = decoded.as_ref();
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
                        startup.console(Genesis::new(rom, locale, startup.six(rom)))
                    }
                    System::Pico => {
                        let region = startup.region.unwrap_or_else(|| pico::region(rom));
                        let locale = Locale::new(region, startup.fifty);
                        startup.console(Genesis::pico(rom, locale))
                    }
                };
                (hw, *blake3::hash(rom).as_bytes())
            }
        };
        Ok(Self::new(hardware, image))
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
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &{
        const AIM: [(u32, &str); 3] = [
            (GUN_X, "Gun X"),
            (GUN_Y, "Gun Y"),
            (GUN_OFF_SCREEN, "Gun off screen"),
        ];
        const GUN: usize = GUN_BUTTONS.len() + AIM.len();
        let mut labels = [InputDescriptor {
            port: 0,
            control: REVERSE,
            description: "",
        }; PORTS * BUTTONS.len() + 3 * GUN + STICK.len() + TABLET.len()];
        let mut i = 0;
        // The Light Phaser is in port 1; the Genesis guns are in port 2.
        while i < 3 * GUN {
            let n = i % GUN;
            let (id, description) = if n < AIM.len() {
                AIM[n]
            } else {
                GUN_BUTTONS[n - AIM.len()]
            };
            labels[PORTS * BUTTONS.len() + i] = InputDescriptor {
                port: (i / GUN) as u32,
                control: gun(id),
                description,
            };
            i += 1;
        }
        i = 0;
        while i < STICK.len() {
            labels[PORTS * BUTTONS.len() + 3 * GUN + i] = InputDescriptor {
                port: 0,
                control: STICK[i],
                description: ["Paddle or trackball X", "Trackball Y"][i],
            };
            i += 1;
        }
        i = 0;
        while i < TABLET.len() {
            let (control, description) = TABLET[i];
            labels[PORTS * BUTTONS.len() + 3 * GUN + STICK.len() + i] = InputDescriptor {
                port: 0,
                control,
                description,
            };
            i += 1;
        }
        i = 0;
        while i < PORTS * BUTTONS.len() {
            let (button, description) = BUTTONS[i % BUTTONS.len()];
            labels[i] = InputDescriptor {
                port: (i / BUTTONS.len()) as u32,
                control: button.control(),
                description,
            };
            i += 1;
        }
        labels
    };
    fn joypad_subclasses(&self) -> &'static [&'static str] {
        match self.hardware {
            Hardware::Sixteen(ref m) if m.bus.pico.is_some() => &[],
            Hardware::Sixteen(_) => &["MD Joypad 3 Button", "MD Joypad 6 Button"],
            Hardware::Eight(ref m) if m.bus.accessory.is_some() => &["Control Pad"],
            _ => &[],
        }
    }
    fn set_joypad_subclass(&mut self, port: u32, subclass: Option<u8>) {
        if let Hardware::Sixteen(m) = &mut self.hardware
            && m.bus.pico.is_none()
        {
            let six = match subclass {
                None => None,
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => return,
            };
            m.select_pad(port as usize, six);
        }
        if let Hardware::Eight(m) = &mut self.hardware
            && port == 0
            && let Some(accessory) = &mut m.bus.accessory
        {
            // The game's controller is the default; asking for a pad replaces it.
            accessory.attached = subclass.is_none();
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
    ];
    /// Only a disc from the same region needs each file.
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        bios(Region::America),
        bios(Region::Japan),
        bios(Region::Europe),
    ];
    // Consoles are told apart by file name, and discs refer to other files.
    const NEED_FULLPATH: bool = true;
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] =
        &[SYSTEM, PAD, REGION, VIDEO, SMS_FM, AUDIO_FILTER];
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
        if let Some(disc) = Disc::load(&content.file, path.as_deref(), &extension)? {
            return Self::build_cd(disc, options, &firmware);
        }
        Self::build(Some((&media::read(content)?, &extension)), options)
    }
    fn load_with_firmware(
        content: Content<'_>,
        options: &[(&str, &str)],
        _firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        Self::load_configured(content, options)
    }
    fn load_configured(content: Content<'_>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        match content {
            Content::None => Self::build(None, options),
            Content::Bytes(bytes) => Self::build(Some((bytes, "")), options),
        }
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
            Hardware::Sixteen(m) => m.save_ram().len(),
        }
    }
    fn init_save_ram(&self, bytes: &mut [u8]) {
        match &self.hardware {
            Hardware::Sixteen(m) if m.bus.mcd.is_some() => mcd::format_save(bytes),
            Hardware::Sixteen(m) => bytes.fill(m.bus.board.erased),
            _ => bytes.fill(0xff),
        }
    }
    fn state_bytes(&self) -> usize {
        HEADER
            + DIGEST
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
        let (body, hash) = bytes.split_at_mut(bytes.len() - DIGEST);
        let mut w = Writer::new(&mut *body);
        w.bytes(b"RFLXSEGA")?;
        w.version(2)?;
        w.bytes(&self.image)?;
        w.write(&self.hardware.profile())?;
        match &self.hardware {
            Hardware::Eight(m) => m.encode(&mut w)?,
            Hardware::Sixteen(m) => m.encode(&mut w)?,
            Hardware::Fixture(_) => unreachable!(),
        }
        w.finish()?;
        hash.copy_from_slice(blake3::hash(body).as_bytes());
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
        let (body, hash) = bytes.split_at(bytes.len() - DIGEST);
        if hash != blake3::hash(body).as_bytes() {
            return Err("damaged snapshot".into());
        }
        let mut r = Reader::new(body);
        if r.bytes(8)? != b"RFLXSEGA" {
            return Err("not a Sega state".into());
        }
        r.version(2)?;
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
        if let Hardware::Fixture(m) = &mut self.hardware {
            frame.present(Pixels::Rgb565(&m.step(frame.input(0, REVERSE) != 0)));
            let samples: [_; 800] = std::array::from_fn(|i| {
                let left = if i % 100 < 50 { 2048 } else { -2048 };
                StereoSample { left, right: -left }
            });
            frame.write_audio(&samples)?;
            return Ok(Step::Continue);
        }
        let pads = [0, 1, 2, 3].map(|port| buttons(frame.joypad(port)));
        match &mut self.hardware {
            Hardware::Eight(m) => {
                frame.copy_save_ram_into(&mut m.bus.board.save)?;
                let host = Host {
                    aim: aim(frame, 0),
                    stick: STICK.map(|axis| frame.input(0, axis)),
                    pointer: [0, 1].map(|axis| frame.input(0, TABLET[axis].0)),
                    pen: frame.input(0, TABLET[2].0) != 0 || frame.input(0, TABLET[3].0) != 0,
                };
                m.frame([pads[0], pads[1]], host, &mut self.audio);
                frame.copy_save_ram_from(&m.bus.board.save)?;
            }
            Hardware::Sixteen(m) => {
                m.aim([1, 2].map(|port| aim(frame, port)));
                m.draw(tablet(frame, pads[0]));
                frame.copy_save_ram_into(m.save_ram_mut())?;
                m.frame(pads, &mut self.audio);
                // Copying half a megabyte takes a while.
                if let Some(save) = m.take_unsaved() {
                    frame.copy_save_ram_from(save)?;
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
