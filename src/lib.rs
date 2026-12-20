//! Sega Master System, Game Gear and Genesis native SDK adapter.
#![forbid(unsafe_code)]
mod cartridge;
mod genesis;
mod m68k;
mod machine;
mod mode4;
mod mode5;
mod pad;
#[cfg(feature = "profile")]
pub mod profile;
mod reset;
mod sms;
mod sound;
#[cfg(test)]
mod tests;
mod ym2612;
mod z80;

use cartridge::System;
use genesis::Genesis;
use machine::{HEIGHT, Machine, WIDTH};
use retroflux_sdk::{
    AvInfo, Button, Content, Control, CoreError, CoreInfo, CoreOption, Device, Emulator,
    FrameContext, Geometry, Joypad, Pixels, Step, StereoSample,
};
use retroflux_state::{Reader, Writer};
use sms::Sms;

const CLOCK: f64 = 53_693_175.;
const FRAME: u64 = 3420 * 262;
// No-BIOS power-on releases /VRES in active line 159. Align the 68000
// first, then the Z80 (GX gen_reset).
const POWER_ON: u64 = ((262 - 192 + 159) * 3420 + 1004) / 7 * 7;
const SYSTEM: &str = "retroflux_genesis_system";
const PAD: &str = "retroflux_genesis_pad";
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
    profile: u8,
    // Host negotiation is not guest state. Reset and restore must retain
    // this mode until the next frame can call configure.
    configured: AvInfo,
    audio: Vec<[i16; 2]>,
}

fn buttons(pad: Joypad) -> u16 {
    use Button::*;
    [Up, Down, Left, Right, B, A, Y, Start, R, X, L, Select]
        .into_iter()
        .enumerate()
        .fold(0, |bits, (i, b)| bits | (u16::from(pad.pressed(b)) << i))
}

impl Hardware {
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
            Hardware::Eight(m) if m.bus.video.is_gear() => (160, 144),
            Hardware::Eight(_) => (256, 192),
            Hardware::Sixteen(md) => (md.bus.video.width(), md.bus.video.height()),
        };
        let ratio = if w == 160 {
            1.2 * w as f64 / h as f64
        } else {
            let dots = CLOCK / if w == 320 { 8. } else { 10. };
            (135_000_000. / 11. / dots) * (w as f64 / (h as f64 * 2.))
        };
        AvInfo {
            geometry: Geometry {
                width: w as u32,
                height: h as u32,
                aspect_ratio: Some(ratio as f32),
            },
            frames_per_second: CLOCK / 262. / 3420.,
            sample_rate_hz: 44100.,
        }
    }
}

impl Emulator for Core {
    const INFO: CoreInfo = CoreInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["sms", "gg", "md", "gen", "bin"],
        supports_no_content: true,
    };
    const OPTIONS: &'static [CoreOption] = &[
        CoreOption {
            key: SYSTEM,
            description: "Cartridge system",
            default: "auto",
            values: &["auto", "sms", "gg", "genesis"],
        },
        CoreOption {
            key: PAD,
            description: "Genesis controller",
            default: "auto",
            values: &["auto", "3-button", "6-button"],
        },
    ];
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] = &[SYSTEM, PAD];
    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Self::load_configured(content, &[])
    }
    fn load_configured(content: Content<'_>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        let (mut system, mut pad) = ("auto", "auto");
        for &(key, value) in options {
            if !Self::OPTIONS
                .iter()
                .any(|opt| opt.key == key && opt.values.contains(&value))
            {
                return Err("invalid Sega startup option".into());
            }
            match key {
                SYSTEM => system = value,
                PAD => pad = value,
                _ => return Err("unknown Sega option".into()),
            }
        }
        let (hardware, profile, image) = match content {
            Content::None => (Hardware::Fixture(Machine::default()), 0, [0; 32]),
            Content::Bytes(rom) => {
                let (hw, id) = match System::resolve(rom, system)? {
                    System::Sms => (Hardware::Eight(Box::new(Sms::new(rom, false))), 1),
                    System::Gear => (Hardware::Eight(Box::new(Sms::new(rom, true))), 2),
                    System::Genesis => {
                        let six = match pad {
                            "auto" => rom[0x190..0x1a0].contains(&b'6'),
                            "3-button" => false,
                            "6-button" => true,
                            _ => return Err("unknown controller".into()),
                        };
                        (
                            Hardware::Sixteen(Box::new(Genesis::new(rom, six))),
                            if six { 4 } else { 3 },
                        )
                    }
                };
                (hw, id, *blake3::hash(rom).as_bytes())
            }
        };
        Ok(Self {
            configured: hardware.mode(),
            hardware,
            profile,
            image,
            audio: Vec::with_capacity(800),
        })
    }
    fn av_info(&self) -> AvInfo {
        self.configured
    }
    fn system_ram(&self) -> &[u8] {
        match &self.hardware {
            Hardware::Fixture(_) => &[],
            Hardware::Eight(m) => &m.bus.board.ram,
            Hardware::Sixteen(m) => &m.bus.ram,
        }
    }
    fn save_ram_bytes(&self) -> usize {
        match &self.hardware {
            Hardware::Fixture(_) => 0,
            Hardware::Eight(m) => m.bus.board.save.len(),
            Hardware::Sixteen(m) => m.bus.board.save.len(),
        }
    }
    fn init_save_ram(&self, bytes: &mut [u8]) {
        bytes.fill(0xff);
    }
    fn state_bytes(&self) -> usize {
        HEADER
            + DIGEST
            + match self.hardware {
                Hardware::Fixture(_) => return 1,
                Hardware::Eight(_) => Sms::SIZE,
                Hardware::Sixteen(_) => Genesis::SIZE,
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
        w.write(&self.profile)?;
        match &self.hardware {
            Hardware::Eight(m) => m.encode(&mut w)?,
            Hardware::Sixteen(m) => m.encode(&mut w)?,
            Hardware::Fixture(_) => unreachable!(),
        }
        w.finish()?;
        hash.copy_from_slice(blake3::hash(body).as_bytes());
        Ok(())
    }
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
        if r.bytes(32)? != self.image || r.read::<u8>()? != self.profile {
            return Err("wrong cartridge or profile".into());
        }
        match &mut self.hardware {
            Hardware::Eight(m) => m.restore(&mut r)?,
            Hardware::Sixteen(m) => m.restore(&mut r)?,
            Hardware::Fixture(_) => unreachable!(),
        }
        r.finish()?;
        Ok(())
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
        let pads = [0, 1].map(|port| buttons(frame.joypad(port)));
        match &mut self.hardware {
            Hardware::Eight(m) => {
                frame.copy_save_ram_into(&mut m.bus.board.save)?;
                m.frame(pads, &mut self.audio);
                frame.copy_save_ram_from(&m.bus.board.save)?;
            }
            Hardware::Sixteen(m) => {
                frame.copy_save_ram_into(&mut m.bus.board.save)?;
                m.frame(pads, &mut self.audio);
                frame.copy_save_ram_from(&m.bus.board.save)?;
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

#[cfg(feature = "diagnostics")]
impl retroflux_sdk::ObservedEmulator<retroflux_trace::watch::Watch> for Core {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        watch: &mut retroflux_trace::watch::Watch,
    ) -> Result<Step, CoreError> {
        let location = retroflux_sdk::Location {
            region: "display",
            offset: 0,
        };
        let Hardware::Fixture(m) = &self.hardware else {
            return Err("display watch requires the diagnostic fixture".into());
        };
        if watch.target() != location {
            return Err("expected display byte zero".into());
        }
        watch.begin_frame();
        let before = m.column;
        let result = self.run_frame(frame)?;
        if let Hardware::Fixture(m) = &self.hardware {
            watch.store(location, 0, None, before, m.column);
        }
        Ok(result)
    }
}
