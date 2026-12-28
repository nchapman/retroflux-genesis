//! Flash chips that keep a homebrew game's save beside its program, from GX
//! 51348f6 core/cart_hw/flash_cfi.c.
//! Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Model {
    /// M29W320EB.
    St,
    /// S29GL064N, model 04.
    Spansion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Read,
    Unlocked,
    Identify,
    Program,
    Erase,
    EraseUnlocked,
    Query,
    Secret,
    SecretUnlocked,
}

const MODES: [Mode; 9] = [
    Mode::Read,
    Mode::Unlocked,
    Mode::Identify,
    Mode::Program,
    Mode::Erase,
    Mode::EraseUnlocked,
    Mode::Query,
    Mode::Secret,
    Mode::SecretUnlocked,
];

/// What a write asks the board to do to its memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    None,
    Program,
    EraseSector,
    EraseChip,
}

/// Words 0x10 to 0x50 of what each chip says about itself.
const QUERY: [[u8; 0x41]; 2] = [
    [
        0x51, 0x52, 0x59, 0x02, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x27, 0x36, 0xb5, 0xc5,
        0x04, 0x00, 0x0a, 0x00, 0x04, 0x00, 0x03, 0x00, 0x16, 0x02, 0x00, 0x00, 0x00, 0x02, 0x07,
        0x00, 0x20, 0x00, 0x3e, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x50, 0x52, 0x49, 0x31, 0x30, 0x00, 0x02, 0x01, 0x01, 0x04, 0x00, 0x00,
        0x00, 0xb5, 0xc5, 0x02, 0x00,
    ],
    [
        0x51, 0x52, 0x59, 0x02, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x27, 0x36, 0x00, 0x00,
        0x07, 0x07, 0x0a, 0x00, 0x03, 0x05, 0x04, 0x00, 0x17, 0x02, 0x00, 0x05, 0x00, 0x02, 0x07,
        0x00, 0x20, 0x00, 0x7e, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x50, 0x52, 0x49, 0x31, 0x33, 0x00, 0x02, 0x01, 0x00, 0x08, 0x00, 0x00,
        0x02, 0xb5, 0xc5, 0x02, 0x01,
    ],
];

/// The one-time area of a ColocoDX cartridge, whose other words are erased.
const COLOCO: [u16; 28] = [
    0x2923, 0xbe84, 0xe16c, 0xd6ae, 0x5290, 0x49f1, 0xf1bb, 0xe9eb, 0xb3a6, 0xdb3c, 0x870c, 0x3e99,
    0x245e, 0x0d1c, 0x06b7, 0x47de, 0xb312, 0x4dc8, 0x43bb, 0x8ba6, 0x1f03, 0x5a7d, 0x0938, 0x251f,
    0x5dd4, 0xcbfc, 0x96f5, 0x453b,
];

#[derive(Clone, Copy, Debug)]
pub(super) struct Flash {
    model: Model,
    coloco: bool,
    mode: Mode,
    /// The last write, as commands take several.
    last: (u16, u16),
}

impl Flash {
    pub fn new(model: Model, coloco: bool) -> Self {
        Self {
            model,
            coloco,
            mode: Mode::Read,
            last: (0, 0),
        }
    }

    /// Take a write to a word address.
    pub fn write(&mut self, address: u32, value: u16) -> Command {
        let mut command = Command::None;
        // The chip decodes less of a command than of data to store.
        let (mut at, mut data) = (address & 0xfff, value & 0xff);
        let unlocks = self.last == (0x555, 0xaa) && (at, data) == (0x2aa, 0x55);
        self.mode = match self.mode {
            Mode::Program => {
                command = Command::Program;
                // Not a command, so GX keeps all of it.
                (at, data) = (address, value);
                Mode::Read
            }
            Mode::Secret if unlocks => Mode::SecretUnlocked,
            Mode::SecretUnlocked if self.last == (0x555, 0x90) && data == 0 => Mode::Read,
            mode @ (Mode::Secret | Mode::SecretUnlocked) => mode,
            _ if data == 0xf0 => Mode::Read,
            Mode::Unlocked => match (at, data) {
                (0x555, 0x80) => Mode::Erase,
                (0x555, 0x88) => Mode::Secret,
                (0x555, 0x90) => Mode::Identify,
                (0x555, 0xa0) => Mode::Program,
                _ => Mode::Unlocked,
            },
            Mode::Erase if unlocks => Mode::EraseUnlocked,
            Mode::Erase => Mode::Erase,
            Mode::EraseUnlocked => match (at, data) {
                (0x555, 0x10) => {
                    command = Command::EraseChip;
                    Mode::Read
                }
                (_, 0x30) => {
                    command = Command::EraseSector;
                    Mode::Read
                }
                _ => Mode::EraseUnlocked,
            },
            _ if unlocks => Mode::Unlocked,
            _ if (at, data) == (0x55, 0x98) => Mode::Query,
            mode => mode,
        };
        // No command matches an address beyond these bits.
        self.last = (at.min(0xffff) as u16, data);
        command
    }

    /// What the chip says about itself at a word address, or nothing if it
    /// shows its memory.
    pub fn read(&self, address: u32) -> Option<u16> {
        match self.mode {
            Mode::Secret | Mode::SecretUnlocked if self.coloco => {
                let word = COLOCO.get(address as usize & 0x7f);
                Some(word.copied().unwrap_or(0xffff))
            }
            Mode::Secret | Mode::SecretUnlocked => Some(0),
            Mode::Identify => Some(match (self.model, address & 15) {
                (Model::St, a) => [0x20, 0x2257, 0, 0][a as usize & 3],
                (Model::Spansion, 0) => 1,
                (Model::Spansion, 1) => 0x227e,
                (Model::Spansion, 14) => 0x2210,
                (Model::Spansion, 15) => 0x2200,
                _ => 0,
            }),
            Mode::Query => {
                let table = &QUERY[self.model as usize];
                let byte = address
                    .checked_sub(0x10)
                    .and_then(|i| table.get(i as usize));
                Some(byte.copied().unwrap_or(0).into())
            }
            _ => None,
        }
    }

    /// Whether reads show something other than memory.
    pub fn answers(&self) -> bool {
        self.read(0).is_some()
    }

    pub const SIZE: usize = 5;

    pub fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&(self.mode as u8))?;
        w.write(&self.last.0)?;
        w.write(&self.last.1)
    }

    pub fn decode(&self, r: &mut Reader<'_>) -> Result<Self> {
        let mode = MODES
            .get(usize::from(r.read::<u8>()?))
            .ok_or_else(|| Error::new(r.position(), Kind::Invariant("flash mode")))?;
        Ok(Self {
            mode: *mode,
            last: (r.read()?, r.read()?),
            ..*self
        })
    }
}

const _: () = assert!(Flash::SIZE == u8::SIZE + 2 * u16::SIZE);
