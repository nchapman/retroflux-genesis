//! Devices that go between the console and a cartridge, from Genesis Plus GX
//! 51348f6 core/cart_hw/ggenie.c, areplay.c and md_cart.c.
//! Copyright (C) 2009–2026 Eke-Eke (Genesis Plus GX), based on documentation
//! by Charles Mac Donald. See NOTICE-Genesis-Plus-GX.md and
//! LICENSE-Genesis-Plus-GX.txt.
//!
//! Unlike in GX, a Game Genie leaves a board that decodes its own first page
//! in charge of it: GX shows plain ROM there, without the board's copy
//! protection or flash commands. Odd code addresses use their whole word.
//!
//! As in GX's libretro build, the Action Replay's switch stays off: it starts
//! the game without applying its codes.
use retroflux_sdk::{CoreError, FirmwareRequirement};
use retroflux_state::{Error, Kind as Fault, Reader, Result, State, Writer};

pub(crate) const CHOICES: &[&str] = &[
    "disabled",
    "game-genie",
    "action-replay",
    "sonic-and-knuckles",
];

const fn file(name: &'static str, size: usize) -> FirmwareRequirement {
    FirmwareRequirement {
        name,
        size,
        required: false,
    }
}
pub(crate) const GENIE: FirmwareRequirement = file("ggenie.bin", 0x8000);
// GX calls either size areplay.bin, but a file here can only have one, and
// one of another size would stop every game from loading.
pub(crate) const REPLAY: FirmwareRequirement = file("areplay_32k.bin", 0x8000);
pub(crate) const PRO_REPLAY: FirmwareRequirement = file("areplay_64k.bin", 0x10000);
pub(crate) const KNUCKLES: FirmwareRequirement = file("sk.bin", 0x200000);
pub(crate) const KNUCKLES_CHIP: FirmwareRequirement = file("sk2chip.bin", 0x40000);

const PAGE: usize = 0x10000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum View {
    /// The device's own program.
    #[default]
    Program,
    Registers,
    Cartridge,
}

const CODES: usize = 6;
/// Register 0 selects what page 0 shows and starts the codes. Its low bits
/// turn on each code.
const SHOW_CARTRIDGE: u16 = 0x400;
const SHOW_REGISTERS: u16 = 0x200;
const LOCK: u16 = 0x100;

#[derive(Clone, Copy, Default)]
pub(crate) struct Genie {
    regs: [u16; 0x20],
    view: View,
    /// The codes are in the cartridge's ROM, and the registers can't change.
    locked: bool,
    /// What the codes replaced.
    old: [u16; CODES],
}

impl Genie {
    /// The codes in use: number, address in ROM and value.
    fn codes(&self) -> impl DoubleEndedIterator<Item = (usize, usize, u16)> + use<> {
        let regs = self.regs;
        (0..CODES)
            .filter(move |code| regs[0] >> code & 1 != 0)
            .map(move |code| {
                let at = 2 + 3 * code;
                let address = u32::from(regs[at] & 0x3f) << 16 | u32::from(regs[at + 1] & !1);
                (code, address as usize, regs[at + 2])
            })
    }

    fn write(&mut self, a: u32, value: u16, word: bool, rom: &mut [u8]) {
        if self.locked {
            return;
        }
        let register = (a as usize >> 1) & 0x1f;
        let [high, low] = self.regs[register].to_be_bytes();
        let value = match (word, a & 1) {
            (true, _) => value,
            (false, 0) => u16::from_be_bytes([value as u8, low]),
            (false, _) => u16::from_be_bytes([high, value as u8]),
        };
        self.regs[register] = value;
        if register == 1 {
            self.regs[1] |= 1;
        }
        if register != 0 {
            return;
        }
        self.view = if value & SHOW_CARTRIDGE != 0 {
            View::Cartridge
        } else if value & SHOW_REGISTERS != 0 {
            View::Registers
        } else {
            View::Program
        };
        if value & LOCK != 0 {
            self.locked = true;
            for (code, at, new) in self.codes() {
                if let Some(cell) = rom.get_mut(at..at + 2) {
                    self.old[code] = u16::from_be_bytes([cell[0], cell[1]]);
                    cell.copy_from_slice(&new.to_be_bytes());
                }
            }
        }
    }

    /// Undo the codes, the last first, since two can share an address.
    fn release(&mut self, rom: &mut [u8]) {
        if std::mem::take(&mut self.locked) {
            for (code, at, _) in self.codes().rev() {
                if let Some(cell) = rom.get_mut(at..at + 2) {
                    cell.copy_from_slice(&self.old[code].to_be_bytes());
                }
            }
        }
    }

    /// Put the codes back in ROM that a snapshot replaced.
    fn reapply(&self, rom: &mut [u8]) {
        if self.locked {
            for (_, at, new) in self.codes() {
                if let Some(cell) = rom.get_mut(at..at + 2) {
                    cell.copy_from_slice(&new.to_be_bytes());
                }
            }
        }
    }
}

impl State for Genie {
    const SIZE: usize = <[u16; 0x20]>::SIZE + 2 + <[u16; CODES]>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.regs)?;
        w.write(&(self.view as u8))?;
        w.write(&self.locked)?;
        w.write(&self.old)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            regs: r.read()?,
            view: match r.read::<u8>()? {
                0 => View::Program,
                1 => View::Registers,
                2 => View::Cartridge,
                _ => {
                    return Err(Error::new(
                        r.position(),
                        Fault::Invariant("Game Genie mode"),
                    ));
                }
            },
            locked: r.read()?,
            old: r.read()?,
        })
    }
}

/// Where an Action Replay has the register that starts the game.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    /// $010006, among those for its codes.
    Low,
    /// $100078.
    High,
}

#[derive(Clone)]
pub(crate) struct Replay {
    start: Start,
    /// The page with its RAM, if it is a Pro.
    page: Option<u8>,
    ram: Box<[u8]>,
    started: bool,
}

impl Replay {
    fn new(rom: &[u8]) -> Option<Self> {
        let named = |at: usize, name: &[u8]| rom[at..].starts_with(name);
        let (start, page) = if named(0x120, b"ACTION REPLAY   ") {
            (Start::Low, None)
        } else if rom[1] == 0x42 && named(0x120, b"ACTION REPLAY 2 ") {
            (Start::Low, Some(0x42))
        } else if rom[1] == 0x60 && named(0x3c6, b"ACTION REPLAY II") {
            (Start::High, Some(0x60))
        } else {
            return None;
        };
        let ram = vec![0xff; if page.is_some() { PAGE } else { 0 }];
        Some(Self {
            start,
            page,
            ram: ram.into(),
            started: false,
        })
    }

    fn has_ram(&self, a: u32) -> bool {
        self.page.is_some_and(|page| a >> 16 == u32::from(page))
    }

    /// False if the write is for the cartridge.
    fn write(&mut self, a: u32, value: u16, word: bool) -> bool {
        if self.has_ram(a) {
            // Only whole words can be written, so a byte goes to both halves.
            let bytes = if word { value } else { (value & 0xff) * 0x101 };
            let at = a as usize & 0xfffe;
            self.ram[at..at + 2].copy_from_slice(&bytes.to_be_bytes());
            return true;
        }
        let (page, register) = match self.start {
            Start::Low => (1, a & 0xffff == 6),
            Start::High => (0x10, a & 0xff == 0x78),
        };
        self.started |= word && a >> 16 == page && register && value == 0xffff;
        word && a >> 16 == page
    }
}

#[derive(Clone)]
pub(crate) enum Device {
    Genie(Genie),
    Replay(Replay),
    /// Whether the chip with *Sonic 2*'s changes covers $300000-$3fffff.
    Knuckles {
        chip: bool,
    },
}

pub(crate) struct LockOn {
    rom: Box<[u8]>,
    chip: Box<[u8]>,
    device: Device,
}

impl LockOn {
    /// The device that an option names, from the files in the system folder.
    pub fn choose<'a>(
        choice: &str,
        file: impl Fn(&str) -> Option<&'a [u8]>,
    ) -> std::result::Result<Option<Self>, CoreError> {
        let need = |wanted: FirmwareRequirement| {
            file(wanted.name).ok_or_else(|| format!("{choice} needs the file {}", wanted.name))
        };
        let device = |device, rom: &[u8], chip: &[u8]| {
            Ok(Some(Self {
                rom: rom.into(),
                chip: chip.into(),
                device,
            }))
        };
        match choice {
            "disabled" => Ok(None),
            "game-genie" => device(Device::Genie(Genie::default()), need(GENIE)?, &[]),
            "action-replay" => {
                let rom = file(PRO_REPLAY.name).map_or_else(|| need(REPLAY), Ok)?;
                let replay = Replay::new(rom).ok_or("this is not an Action Replay ROM")?;
                // The first model has half as much ROM, twice.
                let own = if replay.page.is_none() {
                    &rom[..PAGE / 2]
                } else {
                    rom
                };
                device(Device::Replay(replay), own, &[])
            }
            "sonic-and-knuckles" => {
                let rom = need(KNUCKLES)?;
                if !rom[0x120..].starts_with(b"SONIC & KNUCKLES") {
                    return Err("this is not the Sonic & Knuckles ROM".into());
                }
                device(Device::Knuckles { chip: false }, rom, need(KNUCKLES_CHIP)?)
            }
            _ => Err("unknown lock-on device".into()),
        }
    }

    /// What tells it apart from other devices.
    pub fn identify(&self, image: &mut blake3::Hasher) {
        image.update(b"lock-on");
        image.update(&self.rom);
        image.update(&self.chip);
    }

    /// The ROM that replaces the cartridge's lower half, if any.
    pub fn lower_half(&self) -> Option<&[u8]> {
        matches!(self.device, Device::Knuckles { .. }).then_some(&self.rom)
    }

    /// Whether it answers reads of this address.
    pub fn covers(&self, a: u32) -> bool {
        match &self.device {
            Device::Genie(genie) => a >> 16 == 0 && genie.view != View::Cartridge,
            Device::Replay(replay) => (a >> 16 == 0 && !replay.started) || replay.has_ram(a),
            Device::Knuckles { chip } => *chip && (0x300000..0x400000).contains(&a),
        }
    }

    /// Whether the cartridge's first page can't be read past it.
    pub fn covers_start(&self) -> bool {
        self.covers(0)
    }

    /// The byte at an address that it covers.
    pub fn peek(&self, a: u32) -> u8 {
        match &self.device {
            Device::Genie(genie) if genie.view == View::Registers => {
                genie.regs[(a as usize >> 1) & 0x1f].to_be_bytes()[a as usize & 1]
            }
            Device::Replay(replay) if replay.has_ram(a) => replay.ram[a as usize & 0xffff],
            Device::Knuckles { .. } => self.chip[a as usize & (self.chip.len() - 1)],
            _ => self.rom[a as usize & (self.rom.len() - 1)],
        }
    }

    pub fn read(&self, a: u32, word: bool) -> u16 {
        if word {
            u16::from_be_bytes([a & !1, a | 1].map(|a| self.peek(a)))
        } else {
            self.peek(a).into()
        }
    }

    /// False if the write is for the cartridge, whose ROM is `rom`.
    pub fn write(&mut self, a: u32, value: u16, word: bool, rom: &mut [u8]) -> bool {
        match &mut self.device {
            Device::Genie(genie) if a >> 16 == 0 => {
                genie.write(a, value, word, rom);
                true
            }
            Device::Replay(replay) => replay.write(a, value, word),
            _ => false,
        }
    }

    /// Follow Sega's latch, which also switches the chip.
    pub fn latch(&mut self, value: u8) {
        if let Device::Knuckles { chip } = &mut self.device {
            *chip = value & 1 != 0;
        }
    }

    /// What the reset button does. An Action Replay stays out of the way.
    pub fn reset(&mut self, rom: &mut [u8]) {
        match &mut self.device {
            Device::Genie(genie) => {
                genie.release(rom);
                genie.view = View::Program;
            }
            Device::Replay(_) => (),
            Device::Knuckles { chip } => *chip = false,
        }
    }

    pub fn state_bytes(&self) -> usize {
        match &self.device {
            Device::Genie(_) => Genie::SIZE,
            Device::Replay(replay) => 1 + replay.ram.len(),
            Device::Knuckles { .. } => 1,
        }
    }

    pub fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        match &self.device {
            Device::Genie(genie) => w.write(genie),
            Device::Replay(replay) => {
                w.write(&replay.started)?;
                w.bytes(&replay.ram)
            }
            Device::Knuckles { chip } => w.write(chip),
        }
    }

    pub fn decode(&self, r: &mut Reader<'_>) -> Result<Device> {
        Ok(match &self.device {
            Device::Genie(_) => Device::Genie(r.read()?),
            Device::Replay(replay) => Device::Replay(Replay {
                started: r.read()?,
                ram: r.bytes(replay.ram.len())?.into(),
                ..*replay
            }),
            Device::Knuckles { .. } => Device::Knuckles { chip: r.read()? },
        })
    }

    /// Take its codes out of `rom`, before a snapshot changes that.
    pub fn release(&mut self, rom: &mut [u8]) {
        if let Device::Genie(genie) = &mut self.device {
            genie.release(rom);
        }
    }

    pub fn restore(&mut self, device: Device, rom: &mut [u8]) {
        if let Device::Genie(genie) = &device {
            genie.reapply(rom);
        }
        self.device = device;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{genesis::Genesis, m68k::Bus as _, region::Region};

    fn device(choice: &str, files: &[(FirmwareRequirement, Vec<u8>)]) -> LockOn {
        let file = |name: &str| {
            let found = files.iter().find(|(wanted, _)| wanted.name == name);
            found.map(|(_, bytes)| &bytes[..])
        };
        LockOn::choose(choice, file).unwrap().unwrap()
    }

    /// A ROM whose every page starts with its own number, after `first`.
    fn numbered(first: u8, size: usize) -> Vec<u8> {
        let mut rom = vec![0; size];
        for (page, bytes) in rom.chunks_mut(PAGE).enumerate() {
            bytes[..4].copy_from_slice(&[first + page as u8, 1, 2, 3]);
        }
        rom
    }

    fn console(rom: &[u8], lock_on: LockOn) -> Genesis {
        Genesis::with_lock_on(rom, Some(lock_on), Region::America, false)
    }

    fn genie() -> LockOn {
        device("game-genie", &[(GENIE, numbered(0x80, GENIE.size))])
    }

    /// Change the word at `address`, in the Game Genie's first code.
    fn enter_code(md: &mut Genesis, address: u32, value: u16) {
        md.bus.write16(0, 4, (address >> 16) as u16);
        md.bus.write16(0, 6, address as u16);
        md.bus.write16(0, 8, value);
        md.bus.write16(0, 0, SHOW_CARTRIDGE | LOCK | 1);
    }

    fn knuckles() -> LockOn {
        let mut rom = numbered(0x80, KNUCKLES.size);
        rom[0x120..0x130].copy_from_slice(b"SONIC & KNUCKLES");
        let chip = numbered(0xc0, KNUCKLES_CHIP.size);
        device(
            "sonic-and-knuckles",
            &[(KNUCKLES, rom), (KNUCKLES_CHIP, chip)],
        )
    }

    #[test]
    fn a_game_genie_shows_its_program_then_the_cartridge_with_codes() {
        let mut md = console(&numbered(0, 0x80000), genie());
        assert_eq!(md.bus.read16(0, 0, 0), 0x8001);
        assert_eq!(md.bus.read16(0, 0x10000, 0), 0x0101);
        enter_code(&mut md, 0x30002, 0xbeef);
        assert_eq!(md.bus.read16(0, 0, 0), 0x0001);
        assert_eq!(md.bus.read16(0, 0x30002, 0), 0xbeef);
        // The registers can't change any more.
        md.bus.write16(0, 0, 0);
        assert_eq!(md.bus.read16(0, 0, 0), 0x0001);
    }

    #[test]
    fn a_game_genie_shows_registers_as_bytes_and_words() {
        let mut md = console(&numbered(0, 0x80000), genie());
        md.bus.write16(0, 4, 0x1234);
        md.bus.write_byte(0, 5, 0x56);
        md.bus.write16(0, 0, SHOW_REGISTERS);
        assert_eq!(md.bus.read16(0, 4, 0), 0x1256);
        assert_eq!(md.bus.read_byte(0, 4, 0), 0x12);
        assert_eq!(md.bus.read_byte(0, 5, 0), 0x56);
    }

    #[test]
    fn reset_takes_codes_out_even_when_two_share_an_address() {
        let mut md = console(&numbered(0, 0x80000), genie());
        for (code, value) in [(0, 0x1111), (1, 0x2222)] {
            md.bus.write16(0, 4 + 6 * code, 3);
            md.bus.write16(0, 6 + 6 * code, 2);
            md.bus.write16(0, 8 + 6 * code, value);
        }
        md.bus.write16(0, 0, SHOW_CARTRIDGE | LOCK | 3);
        assert_eq!(md.bus.read16(0, 0x30002, 0), 0x2222);
        md.reset();
        assert_eq!(md.bus.read16(0, 0, 0), 0x8001);
        assert_eq!(md.bus.read16(0, 0x30002, 0), 0x0203);
    }

    #[test]
    fn a_state_brings_its_own_codes() {
        let rom = numbered(0, 0x80000);
        let mut md = console(&rom, genie());
        let save = |md: &Genesis| {
            let mut bytes = vec![0; md.state_bytes()];
            md.encode(&mut Writer::new(&mut bytes)).unwrap();
            bytes
        };
        let before = save(&md);
        enter_code(&mut md, 0x30002, 0xbeef);
        let after = save(&md);
        md.restore(Reader::new(&before)).unwrap();
        assert_eq!(md.bus.read16(0, 0, 0), 0x8001);
        assert_eq!(md.bus.read16(0, 0x30002, 0), 0x0203);

        let mut other = console(&rom, genie());
        enter_code(&mut other, 0x40002, 0xdead);
        other.restore(Reader::new(&after)).unwrap();
        assert_eq!(other.bus.read16(0, 0x30002, 0), 0xbeef);
        assert_eq!(other.bus.read16(0, 0x40002, 0), 0x0203);
        other.reset();
        assert_eq!(other.bus.read16(0, 0x30002, 0), 0x0203);
    }

    #[test]
    fn a_state_keeps_codes_out_of_the_dsp_program() {
        let mut rom = numbered(0, 0x80000);
        rom[0x1c8..0x1ca].copy_from_slice(b"SV");
        let mut md = console(&rom, genie());
        let program = |md: &Genesis| md.bus.board.svp.as_ref().unwrap().program_word(0x800);
        enter_code(&mut md, 0x1000, 0xbeef);
        assert_eq!(program(&md), 0);
        let mut state = vec![0; md.state_bytes()];
        md.encode(&mut Writer::new(&mut state)).unwrap();
        md.restore(Reader::new(&state)).unwrap();
        assert_eq!(program(&md), 0);
        assert_eq!(md.bus.read16(0, 0x1000, 0), 0xbeef);
    }

    #[test]
    fn dma_sees_the_registers_too() {
        let mut md = console(&numbered(0, 0x80000), genie());
        md.bus.write16(0, 4, 0x1234);
        md.bus.write16(0, 0, SHOW_REGISTERS);
        assert_eq!(md.bus.data_word(4), 0x1234);
    }

    #[test]
    fn every_action_replay_starts_the_game_from_its_own_register() {
        let models: [(_, u8, usize, &[u8], u32, u32); 3] = [
            (REPLAY, 0xff, 0x120, b"ACTION REPLAY   ", 0x010006, 0),
            (
                PRO_REPLAY,
                0x42,
                0x120,
                b"ACTION REPLAY 2 ",
                0x010006,
                0x420000,
            ),
            (
                PRO_REPLAY,
                0x60,
                0x3c6,
                b"ACTION REPLAY II",
                0x100078,
                0x600000,
            ),
        ];
        for (file, stack, at, name, start, ram) in models {
            let mut rom = numbered(0x80, file.size);
            rom[1] = stack;
            rom[at..at + name.len()].copy_from_slice(name);
            let lock_on = device("action-replay", &[(file, rom)]);
            let mut md = console(&numbered(0, 0x80000), lock_on);
            assert_eq!(md.bus.read_byte(0, 0, 0), 0x80);
            if ram != 0 {
                md.bus.write16(0, ram + 2, 0x1234);
                assert_eq!(md.bus.read16(0, ram + 2, 0), 0x1234);
                md.bus.write_byte(0, ram + 2, 0x56);
                assert_eq!(md.bus.read16(0, ram + 2, 0), 0x5656);
            }
            md.bus.write16(0, start, 0xfffe);
            assert_eq!(md.bus.read_byte(0, 0, 0), 0x80);
            md.bus.write16(0, start, 0xffff);
            assert_eq!(md.bus.read_byte(0, 0, 0), 0);
            md.reset();
            assert_eq!(md.bus.read_byte(0, 0, 0), 0, "it stays out of the way");
        }
    }

    #[test]
    fn sonic_and_knuckles_covers_the_lower_half() {
        let mut md = console(&numbered(0, 0x400000), knuckles());
        assert_eq!(md.bus.read_byte(0, 0, 0), 0x80);
        assert_eq!(md.bus.read_byte(0, 0x1f0000, 0), 0x9f);
        assert_eq!(md.bus.read_byte(0, 0x200000, 0), 0x20);
        assert_eq!(md.bus.read_byte(0, 0x3f0000, 0), 0x3f);
        // Four copies of its chip replace the last megabyte.
        md.bus.write_byte(0, 0xa130f1, 1);
        assert_eq!(md.bus.read_byte(0, 0x2f0000, 0), 0x2f);
        assert_eq!(md.bus.read_byte(0, 0x310000, 0), 0xc1);
        assert_eq!(md.bus.read_byte(0, 0x3f0000, 0), 0xc3);
        md.reset();
        assert_eq!(md.bus.read_byte(0, 0x3f0000, 0), 0x3f);
    }

    #[test]
    fn a_small_cartridge_repeats_above_sonic_and_knuckles() {
        let mut rom = numbered(0, 0x100000);
        // No RAM of its own.
        rom[0x150..0x164].copy_from_slice(b"SONIC THE HEDGEHOG 2");
        let mut md = console(&rom, knuckles());
        assert_eq!(md.bus.read_byte(0, 0x210000, 0), 1);
        assert_eq!(md.bus.read_byte(0, 0x310000, 0), 1);
    }

    #[test]
    fn a_program_that_never_runs_does_not_choose_the_board() {
        let mut rom = numbered(0, 0x300000);
        for at in [0x1000, 0x2000] {
            rom[at..at + 4].copy_from_slice(&[0, 0xa1, 0x30, 0xf3]);
        }
        let mut md = console(&rom, knuckles());
        assert_eq!(md.bus.read_byte(0, 0, 0), 0x80);
    }

    #[test]
    fn missing_and_unknown_files_are_named() {
        let error = |choice, name: &str, bytes: &[u8]| {
            let file = |wanted: &str| (wanted == name).then_some(bytes);
            LockOn::choose(choice, file).err().unwrap().to_string()
        };
        assert!(error("game-genie", "", &[]).contains("ggenie.bin"));
        assert!(error("action-replay", "", &[]).contains("areplay_32k.bin"));
        assert!(error("sonic-and-knuckles", "", &[]).contains("sk.bin"));
        let blank = vec![0; KNUCKLES.size];
        assert!(error("sonic-and-knuckles", "sk.bin", &blank).contains("not the Sonic"));
        assert!(
            error("action-replay", "areplay_64k.bin", &blank[..PAGE]).contains("not an Action")
        );
    }
}
