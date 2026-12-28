//! Sega Pico drawing tablet and storybook, from GX 51348f6 core/mem68k.c
//! (`pico_read_byte`) and libretro/libretro.c.
//! Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! The speech chip isn't emulated here or in GX, so games run without their
//! recorded voices. GX always reports its queue empty, which hangs games that
//! fill it with silence and wait for the free space to run out. Here the queue
//! counts what is written and empties every frame, about as fast as the chip
//! would play 4-bit samples.
use retroflux_state::{Reader, Writer};

/// Host input for one frame.
#[derive(Clone, Copy, Default)]
pub struct Tablet {
    /// Signed host coordinates across the tablet.
    pub at: [i16; 2],
    /// Up, down, left and right from bit 0, then red (bit 4) and pen (bit 7).
    pub buttons: u8,
    /// Whether the host asks for the previous and the next page.
    pub turn: [bool; 2],
    /// As `turn`, from a control that stays down until released.
    pub hold: [bool; 2],
}

pub struct Pico {
    tablet: Tablet,
    /// Pages turned, 0 when the storybook is closed.
    page: u8,
    /// Page controls held in the last frame, which don't turn again.
    held: [bool; 2],
    /// Bytes of speech waiting to be played.
    queued: u8,
    version: u8,
}

/// Size of the speech queue in bytes.
const QUEUE: u8 = 0x3f;
const RED: u8 = 0x10;
const PEN: u8 = 0x80;

impl Tablet {
    pub const fn buttons(directions: u8, red: bool, pen: bool) -> u8 {
        (directions & 15) | if red { RED } else { 0 } | if pen { PEN } else { 0 }
    }
}

/// CRC-32 of cartridges whose header is blank. All were sold in Japan, most
/// of them for the Copera, Yamaha's version of the console.
const UNNAMED: [u32; 12] = [
    0x0c9b_ae2f, // Doraemon - Nobita no Doubutsu Land
    0x0cb5_727d, // Mike to Asobou Tobidase Milky Way
    0x1041_e52a, // Copera no Kono Oto Naani
    0x24aa_1251, // Do Re Mi Fa Densetsu
    0x5798_8dc7, // Ultra Hero Touch
    0x9a5d_d562, // Copera no Chikyuu Daisuki
    0x9b05_acc9, // Melody Land
    0xa7d3_3072, // Copera no Time Machine
    0xb25e_7134, // Outa no Canvas
    0xd1ae_e834, // Otto Katachitchi
    0xe330_151a, // Alice in Oshare-Land
    0xec92_4165, // Soreike! Anpanman Onamae Naani
];

fn unnamed(rom: &[u8]) -> bool {
    let blank = rom
        .get(0x100..0x110)
        .is_some_and(|name| matches!(name[0], 0 | 0xff) && name.iter().all(|&b| b == name[0]));
    blank && UNNAMED.contains(&crc32fast::hash(rom))
}

/// GX loadrom.c looks for "SEGA PICO". Licensed cartridges carry other names.
pub fn installed(rom: &[u8]) -> bool {
    rom.get(0x100..0x110).is_some_and(|name| {
        name.windows(4).any(|part| part == b"PICO")
            || name.starts_with(b"IMA IKUNO")
            || name.starts_with(b"SEGA IAC")
    }) || unnamed(rom)
}

/// Region lines as the version register shows them. The first region sold in
/// wins, in the order America, Japan, Europe.
fn version(rom: &[u8]) -> u8 {
    let field: [u8; 4] = rom
        .get(0x1f0..0x1f4)
        .and_then(|field| field.try_into().ok())
        .unwrap_or_default();
    let regions = match field.map(|c| c.to_ascii_uppercase()) {
        [b'E', b'U', b'R', _] => 8,
        [b'J', b'A', b'P', _] => 1,
        [b'U', b'S', b'A', _] => 4,
        letters => letters.into_iter().fold(0, |regions, c| {
            regions
                | match c {
                    b'U' => 4,
                    b'J' | b'K' => 1,
                    b'E' => 8,
                    0..16 => c,
                    b'0'..=b'9' => c - b'0',
                    b'A'..=b'F' => c - b'A' + 10,
                    _ => 0,
                }
        }),
    };
    if regions & 4 != 0 || (regions == 0 && !unnamed(rom)) {
        0x40
    } else if regions & 1 != 0 || regions == 0 {
        0
    } else if regions & 8 != 0 {
        0x60
    } else {
        0x20
    }
}

impl Pico {
    pub const SIZE: usize = 4;

    pub fn new(rom: &[u8]) -> Self {
        Self {
            tablet: Tablet::default(),
            page: 0,
            held: [false; 2],
            queued: 0,
            version: version(rom),
        }
    }

    pub fn update(&mut self, tablet: Tablet) {
        for (i, step) in [7, 1].into_iter().enumerate() {
            if tablet.turn[i] || (tablet.hold[i] && !self.held[i]) {
                self.page = (self.page + step) & 7;
            }
        }
        self.held = tablet.hold;
        self.queued = 0;
        self.tablet = tablet;
    }

    /// The byte behind an address, or `None` where nothing drives the bus.
    pub fn read(&self, address: u32) -> Option<u8> {
        let place = |axis: usize, first: i32, last: i32| {
            let at = i32::from(self.tablet.at[axis]) + 0x7fff;
            (first + at * (last - first) / 0xfffe).to_be_bytes()
        };
        Some(match address as u8 {
            0x01 => self.version,
            0x03 => !self.tablet.buttons,
            0x05 => place(0, 0x3c, 0x17c)[2],
            0x07 => place(0, 0x3c, 0x17c)[3],
            0x09 => place(1, 0x1fc, 0x2f7)[2],
            0x0b => place(1, 0x1fc, 0x2f7)[3],
            0x0d => ((1u16 << self.page) - 1) as u8,
            0x10 => 0xff,
            0x11 => 0xff - self.queued,
            0x12 => 0x80,
            _ => return None,
        })
    }

    pub fn write(&mut self, address: u32) {
        if matches!(address as u8, 0x10 | 0x11) {
            self.queued = QUEUE.min(self.queued + 1);
        }
    }

    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.page)?;
        w.write(&self.held)?;
        w.write(&self.queued)
    }

    pub fn decode(&self, r: &mut Reader<'_>) -> Result<Self, retroflux_sdk::CoreError> {
        let page = r.read()?;
        let held = r.read()?;
        let queued = r.read()?;
        if page > 7 || queued > QUEUE {
            return Err("invalid Pico state".into());
        }
        Ok(Self {
            tablet: self.tablet,
            page,
            held,
            queued,
            version: self.version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rom(name: &[u8], region: &[u8]) -> Vec<u8> {
        let mut rom = vec![0; 0x400];
        rom[0x100..0x100 + name.len()].copy_from_slice(name);
        rom[0x1f0..0x1f0 + region.len()].copy_from_slice(region);
        rom
    }

    #[test]
    fn cartridges_are_known_by_their_console_name() {
        for name in [&b"SEGA PICO"[..], b"SEGATOYS PICO", b"IMA IKUNOJYUKU"] {
            assert!(installed(&rom(name, b"J")));
        }
        assert!(!installed(&rom(b"SEGA GENESIS", b"J")));
        assert!(!installed(&[]));
    }

    #[test]
    fn version_follows_the_cartridge_region() {
        for (region, version) in [
            (&b"U"[..], 0x40),
            (b"J", 0),
            (b"8", 0x60),
            (b"EUR", 0x60),
            (b"5", 0x40),
            (b"\xff\xff\xff\xff", 0x40),
        ] {
            assert_eq!(Pico::new(&rom(b"", region)).read(0x800001), Some(version));
        }
    }

    #[test]
    fn pen_position_and_buttons_reach_the_registers() {
        let mut pico = Pico::new(&[]);
        let word =
            |pico: &Pico, a| u16::from_be_bytes([pico.read(a).unwrap(), pico.read(a + 2).unwrap()]);
        for (at, x, y) in [(-32767, 0x3c, 0x1fc), (32767, 0x17c, 0x2f7)] {
            pico.update(Tablet {
                at: [at; 2],
                buttons: Tablet::buttons(1, true, true),
                ..Tablet::default()
            });
            assert_eq!([word(&pico, 5), word(&pico, 9)], [x, y]);
            assert_eq!(pico.read(3), Some(!0x91));
        }
        assert_eq!(pico.read(0), None);
    }

    #[test]
    fn queued_speech_takes_up_space_until_it_is_played() {
        let mut pico = Pico::new(&[]);
        let free = |pico: &Pico| pico.read(0x11).unwrap() & 0x3f;
        assert_eq!(free(&pico), 63);
        pico.write(0x10);
        pico.write(0x11);
        assert_eq!(free(&pico), 61);
        (0..100).for_each(|_| pico.write(0x10));
        assert_eq!(free(&pico), 0);
        pico.update(Tablet::default());
        assert_eq!(free(&pico), 63);
    }

    #[test]
    fn a_held_control_turns_one_page() {
        let mut pico = Pico::new(&[]);
        let next = Tablet {
            hold: [false, true],
            ..Tablet::default()
        };
        for tablet in [next, next, Tablet::default(), next] {
            pico.update(tablet);
        }
        assert_eq!(pico.read(0x0d), Some(3));
        let wheel = Tablet {
            turn: [true, false],
            ..Tablet::default()
        };
        for _ in 0..3 {
            pico.update(wheel);
        }
        assert_eq!(pico.read(0x0d), Some(0x7f));
    }
}
