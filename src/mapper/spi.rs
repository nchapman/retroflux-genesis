//! The 64 KiB serial EEPROM of T-5740 cartridges, from GX 51348f6
//! core/cart_hw/eeprom_spi.c.
//! Copyright (C) 2012-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

const DATA: u8 = 1;
const CLOCK: u8 = 2;
/// Low pauses the chip.
const HOLD: u8 = 4;
/// Low selects the chip.
const SELECT: u8 = 8;

const PAGE: u16 = 0x7f;
const WRITES_ENABLED: u8 = 2;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Opcode,
    Address,
    Write,
    Read,
}

const PHASES: [Phase; 5] = [
    Phase::Idle,
    Phase::Opcode,
    Phase::Address,
    Phase::Write,
    Phase::Read,
];

#[derive(Clone, Copy)]
pub(super) struct Spi {
    phase: Phase,
    clock: bool,
    pub out: bool,
    status: u8,
    opcode: u8,
    buffer: u8,
    address: u16,
    /// Bits moved in this phase.
    bits: u8,
}

impl Spi {
    pub fn new() -> Self {
        Self {
            phase: Phase::Opcode,
            clock: false,
            out: true,
            status: 0,
            opcode: 0,
            buffer: 0,
            address: 0,
            bits: 0,
        }
    }

    pub fn write(&mut self, lines: u8, cells: &mut [u8]) {
        let clock = lines & CLOCK != 0;
        let rises = clock && !self.clock;
        self.clock = clock;
        if lines & HOLD == 0 {
            return;
        }
        if lines & SELECT != 0 {
            self.enter(Phase::Opcode);
            self.out = true;
            self.opcode = 0;
        } else if rises {
            self.shift(lines & DATA, cells);
        }
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.bits = 0;
    }

    fn shift(&mut self, bit: u8, cells: &mut [u8]) {
        self.bits += 1;
        match self.phase {
            Phase::Idle => self.bits = 0,
            Phase::Opcode => {
                self.opcode = self.opcode << 1 | bit;
                if self.bits == 8 {
                    self.begin();
                }
            }
            Phase::Address => {
                self.address = self.address << 1 | u16::from(bit);
                if self.bits == 16 && self.opcode & 1 != 0 {
                    self.buffer = cells[usize::from(self.address)];
                    self.enter(Phase::Read);
                } else if self.bits == 16 {
                    self.enter(Phase::Write);
                }
            }
            Phase::Write => {
                self.buffer = self.buffer << 1 | bit;
                if self.bits == 8 {
                    self.store(cells);
                }
            }
            Phase::Read => {
                self.out = self.buffer >> (8 - self.bits) & 1 != 0;
                if self.bits == 8 {
                    self.bits = 0;
                    if self.opcode == 3 {
                        self.address = self.address.wrapping_add(1);
                        self.buffer = cells[usize::from(self.address)];
                    }
                }
            }
        }
    }

    fn begin(&mut self) {
        let phase = match self.opcode {
            1 => Phase::Write,
            2 | 3 => Phase::Address,
            4 => {
                self.status &= !WRITES_ENABLED;
                Phase::Idle
            }
            5 => {
                self.buffer = self.status;
                Phase::Read
            }
            6 => {
                self.status |= WRITES_ENABLED;
                Phase::Idle
            }
            _ => Phase::Idle,
        };
        self.enter(phase);
    }

    fn store(&mut self, cells: &mut [u8]) {
        self.bits = 0;
        if self.opcode & 1 != 0 {
            self.status = (self.status & WRITES_ENABLED) | (self.buffer & 0x0c);
            self.phase = Phase::Idle;
            return;
        }
        let protected = match self.status >> 2 & 3 {
            0 => 0x10000,
            1 => 0xc000,
            2 => 0x8000,
            _ => 0,
        };
        let i = usize::from(self.address);
        if self.status & WRITES_ENABLED != 0 && i < protected {
            cells[i] = self.buffer;
        }
        // A run of writes wraps within its page.
        self.address = (self.address & !PAGE) | (self.address.wrapping_add(1) & PAGE);
    }

    pub const SIZE: usize = 9;

    pub fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&(self.phase as u8))?;
        w.write(&self.clock)?;
        w.write(&self.out)?;
        w.write(&self.status)?;
        w.write(&self.opcode)?;
        w.write(&self.buffer)?;
        w.write(&self.address)?;
        w.write(&self.bits)
    }

    pub fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let phase = PHASES.get(usize::from(r.read::<u8>()?)).copied();
        let spi = Self {
            phase: phase.unwrap_or(Phase::Idle),
            clock: r.read()?,
            out: r.read()?,
            status: r.read()?,
            opcode: r.read()?,
            buffer: r.read()?,
            address: r.read()?,
            bits: r.read()?,
        };
        let length = if spi.phase == Phase::Address { 16 } else { 8 };
        if phase.is_none() || spi.bits >= length {
            return Err(Error::new(r.position(), Kind::Invariant("serial phase")));
        }
        Ok(spi)
    }
}

const _: () = assert!(Spi::SIZE == 5 * u8::SIZE + 2 * bool::SIZE + u16::SIZE);
