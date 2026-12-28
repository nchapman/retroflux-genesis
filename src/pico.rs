//! Sega Pico drawing tablet and storybook, from GX 51348f6 core/mem68k.c
//! (`pico_read_byte`) and libretro/libretro.c.
//! Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! The speech chip isn't emulated here or in GX, so games run without their
//! recorded voices. GX always reports its queue empty and never asks for more,
//! which hangs games that wait for either. Here the queue counts what is
//! written, empties about as fast as the chip would play it, and interrupts
//! the 68000 when it runs low. The registers follow the hardware descriptions
//! in MAME's src/mame/sega/segapico.cpp (David Haywood) and PicoDrive's
//! pico/pico (notaz, irixxxx). No code is taken from either.
use crate::region::Region;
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
    /// The speech control register, as written.
    control: u16,
    /// The chip asks for more speech.
    low: bool,
    version: u8,
}

/// Size of the speech queue in bytes.
const QUEUE: u8 = 0x3f;
/// The chip asks for more when it plays a byte and has fewer than this left.
const LOW: u8 = 16;
/// Scanlines that a byte lasts: two 4-bit samples at 8 kHz.
const LINES_PER_BYTE: u64 = 4;
/// The 68000 interrupt level for that.
pub const INTERRUPT: u8 = 3;
// Bits of the control register.
const RESET: u16 = 0x8000;
const ASKS: u16 = 0x4000;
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

/// Where a cartridge was sold.
pub fn region(rom: &[u8]) -> Region {
    // The first cartridges don't say. They are Japanese.
    if Region::sold_in(rom).is_none() && unnamed(rom) {
        Region::Japan
    } else {
        Region::of_cartridge(rom)
    }
}

/// What a console says of itself. GX gives the Genesis's region bits, which
/// some games refuse: The Lion King's lock accepts one value for every NTSC
/// Pico and one for PAL, and a Japanese game waits for the former.
const fn version(region: Region) -> u8 {
    match region {
        Region::Japan | Region::America => 0x40,
        Region::JapanPal | Region::Europe => 0x20,
    }
}

impl Pico {
    pub const SIZE: usize = 7;

    pub fn new(region: Region) -> Self {
        Self {
            tablet: Tablet::default(),
            page: 0,
            held: [false; 2],
            queued: 0,
            control: 0,
            low: false,
            version: version(region),
        }
    }

    pub fn update(&mut self, tablet: Tablet) {
        for (i, step) in [7, 1].into_iter().enumerate() {
            if tablet.turn[i] || (tablet.hold[i] && !self.held[i]) {
                self.page = (self.page + step) & 7;
            }
        }
        self.held = tablet.hold;
        self.tablet = tablet;
    }

    /// The console's reset button, which leaves the pages as they are.
    pub fn reset(&mut self) {
        (self.queued, self.control, self.low) = (0, 0, false);
    }

    /// Play speech until the end of a scanline.
    pub fn play(&mut self, line: u64) {
        if self.queued > 0 && line.is_multiple_of(LINES_PER_BYTE) {
            self.queued -= 1;
            self.low |= self.queued < LOW && self.control & ASKS != 0;
        }
    }

    /// The level of the interrupt that waits to be served, or 0.
    pub fn irq(&self) -> u8 {
        if self.low { INTERRUPT } else { 0 }
    }

    pub fn acknowledge(&mut self) {
        self.low = false;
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
            0x10 => 0,
            0x11 => QUEUE - self.queued,
            // Whether the chip has nothing left to play.
            0x12 => u8::from(self.queued == 0) << 7 | (self.control >> 8) as u8 & 0x7f,
            0x13 => self.control as u8,
            _ => return None,
        })
    }

    pub fn write(&mut self, address: u32, value: u8) {
        match address as u8 {
            0x10 | 0x11 => self.queued = QUEUE.min(self.queued + 1),
            0x12 => {
                self.control = u16::from(value) << 8 | self.control & 0xff;
                if self.control & RESET != 0 {
                    self.queued = 0;
                }
                self.low &= self.control & (RESET | ASKS) == ASKS;
            }
            0x13 => self.control = self.control & 0xff00 | u16::from(value),
            _ => (),
        }
    }

    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.page)?;
        w.write(&self.held)?;
        w.write(&self.queued)?;
        w.write(&self.control)?;
        w.write(&self.low)
    }

    pub fn decode(&self, r: &mut Reader<'_>) -> Result<Self, retroflux_sdk::CoreError> {
        let page = r.read()?;
        let held = r.read()?;
        let queued = r.read()?;
        let control = r.read()?;
        let low = r.read()?;
        if page > 7 || queued > QUEUE {
            return Err("invalid Pico state".into());
        }
        Ok(Self {
            tablet: self.tablet,
            page,
            held,
            queued,
            control,
            low,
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
    fn version_tells_only_the_video_standard() {
        for (region, version) in [
            (&b"U"[..], 0x40),
            (b"J", 0x40),
            (b"8", 0x20),
            (b"EUR", 0x20),
            (b"5", 0x40),
            (b"\xff\xff\xff\xff", 0x40),
        ] {
            assert_eq!(
                Pico::new(super::region(&rom(b"", region))).read(0x800001),
                Some(version)
            );
        }
    }

    #[test]
    fn pen_position_and_buttons_reach_the_registers() {
        let mut pico = Pico::new(Region::America);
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

    fn play(pico: &mut Pico, bytes: u64) {
        (1..=bytes * LINES_PER_BYTE).for_each(|line| pico.play(line));
    }

    #[test]
    fn queued_speech_takes_up_space_until_it_is_played() {
        let mut pico = Pico::new(Region::America);
        let state = |pico: &Pico| [0x10, 0x11, 0x12].map(|a| pico.read(a).unwrap());
        assert_eq!(state(&pico), [0, 63, 0x80]);
        pico.write(0x10, 0);
        pico.write(0x11, 0);
        assert_eq!(state(&pico), [0, 61, 0]);
        (0..100).for_each(|_| pico.write(0x10, 0));
        assert_eq!(state(&pico), [0, 0, 0]);
        play(&mut pico, 62);
        assert_eq!(state(&pico), [0, 62, 0]);
        play(&mut pico, 1);
        assert_eq!(state(&pico), [0, 63, 0x80]);
    }

    #[test]
    fn a_queue_that_runs_low_interrupts_if_it_may() {
        for (control, level) in [(0x49, INTERRUPT), (0x09, 0)] {
            let mut pico = Pico::new(Region::America);
            pico.write(0x12, control);
            play(&mut pico, 1);
            assert_eq!(pico.irq(), 0, "nothing was playing");
            (0..18).for_each(|_| pico.write(0x10, 0));
            play(&mut pico, 2);
            assert_eq!(pico.irq(), 0);
            play(&mut pico, 1);
            assert_eq!(pico.irq(), level);
            pico.acknowledge();
            assert_eq!(pico.irq(), 0);
            play(&mut pico, 1);
            assert_eq!(pico.irq(), level);
        }
    }

    #[test]
    fn a_reset_forgets_the_queue_and_its_interrupt() {
        let mut pico = Pico::new(Region::America);
        pico.write(0x12, 0x49);
        pico.write(0x13, 0xc6);
        assert_eq!([pico.read(0x12), pico.read(0x13)], [Some(0xc9), Some(0xc6)]);
        (0..10).for_each(|_| pico.write(0x10, 0));
        play(&mut pico, 1);
        assert_eq!(pico.irq(), INTERRUPT);
        pico.write(0x12, 0xc9);
        assert_eq!([pico.irq(), pico.read(0x11).unwrap()], [0, 63]);
    }

    #[test]
    fn a_held_control_turns_one_page() {
        let mut pico = Pico::new(Region::America);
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
