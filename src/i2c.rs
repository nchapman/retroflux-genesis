//! Genesis I²C EEPROMs and board wiring, GX 51348f6 core/cart_hw/eeprom_i2c.c.
//! Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use retroflux_state::{Error, Kind, Reader, Result, Writer};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Command,
    Read,
    Write,
    WaitStop,
    AddressHigh,
    AddressLow,
}

const PHASES: [Phase; 7] = [
    Phase::Idle,
    Phase::Command,
    Phase::Read,
    Phase::Write,
    Phase::WaitStop,
    Phase::AddressHigh,
    Phase::AddressLow,
];

/// What follows START.
#[derive(Clone, Copy, PartialEq)]
enum Addressing {
    /// One command byte carries a seven-bit cell and the direction.
    Direct,
    /// A device byte carries up to three block bits, then one address byte.
    Block,
    /// A device byte is followed by two address bytes.
    Wide,
}

#[derive(Clone, Copy)]
pub struct Model {
    addressing: Addressing,
    pub size: usize,
    page: u16,
}

impl Model {
    const fn new(addressing: Addressing, size: usize, page: u16) -> Self {
        Self {
            addressing,
            size,
            page,
        }
    }
    pub const X24C01: Self = Self::new(Addressing::Direct, 128, 4);
    pub const X24C02: Self = Self::new(Addressing::Block, 256, 4);
    pub const C24C02: Self = Self::new(Addressing::Block, 256, 8);
    pub const C24C04: Self = Self::new(Addressing::Block, 512, 16);
    pub const C24C08: Self = Self::new(Addressing::Block, 1024, 16);
    pub const C24C16: Self = Self::new(Addressing::Block, 2048, 16);
    pub const C24C65: Self = Self::new(Addressing::Wide, 8192, 64);
}

#[derive(Clone, Copy)]
struct Chip {
    model: Model,
    phase: Phase,
    // SCL in bit 1, SDA in bit 0.
    pins: u8,
    // Falling SCL selects a bit (1..8) or ACK (9); rising SCL samples it.
    cycle: u8,
    address: u16,
    block: u8,
    shift: u8,
}

impl Chip {
    const fn new(model: Model) -> Self {
        Self {
            model,
            phase: Phase::Idle,
            pins: 3,
            cycle: 0,
            address: 0,
            block: 0,
            shift: 0,
        }
    }

    // GX ORs the block into the cell counter, so a sequential read that
    // leaves an odd block stays there instead of carrying into the next.
    fn cell(&self) -> usize {
        (usize::from(self.block) << 8 | usize::from(self.address)) & (self.model.size - 1)
    }

    fn read(&self, save: &[u8]) -> u8 {
        match (self.phase, self.cycle) {
            (Phase::Read, 1..=8) => (save[self.cell()] >> (8 - self.cycle)) & 1,
            // GX keeps cycle nine asserted through NACK and STOP until START.
            (phase, 9) if phase != Phase::Read => 0,
            _ => self.pins & 1,
        }
    }

    /// Return a byte to commit only on the write acknowledgement clock.
    fn drive(&mut self, value: u8) -> Option<(usize, u8)> {
        let old = std::mem::replace(&mut self.pins, value & 3);
        match (old, self.pins) {
            (3, 2) if self.phase != Phase::WaitStop => {
                self.phase = Phase::Command;
                self.cycle = 0;
                self.shift = 0;
            }
            (2, 3) => self.phase = Phase::Idle,
            _ if matches!(self.phase, Phase::Idle | Phase::WaitStop) => {}
            (2..=3, 0..=1) => {
                if self.cycle == 9 {
                    self.next_byte();
                    self.cycle = 0;
                }
                self.cycle += 1;
            }
            (0..=1, 2..=3) => return self.sample(self.pins & 1),
            _ => {}
        }
        None
    }

    fn next_byte(&mut self) {
        self.phase = match self.phase {
            Phase::Command => {
                let read = self.shift & 1 != 0;
                if self.model.addressing == Addressing::Direct {
                    self.address = u16::from(self.shift >> 1);
                } else {
                    // Only Block chips have address bits in the device byte.
                    if self.model.addressing == Addressing::Block {
                        self.block = (self.shift >> 1) & 7;
                    }
                    if !read {
                        self.address = 0;
                    }
                }
                match self.model.addressing {
                    _ if read => Phase::Read,
                    Addressing::Direct => Phase::Write,
                    Addressing::Block => Phase::AddressLow,
                    Addressing::Wide => Phase::AddressHigh,
                }
            }
            Phase::AddressHigh => Phase::AddressLow,
            Phase::AddressLow => Phase::Write,
            phase => phase,
        };
    }

    fn sample(&mut self, bit: u8) -> Option<(usize, u8)> {
        let last = self.model.size as u16 - 1;
        match (self.phase, self.cycle) {
            (Phase::Read, 9) if bit == 0 => self.address = (self.address + 1) & last,
            (Phase::Read, 9) => self.phase = Phase::WaitStop,
            (Phase::Write, 9) => {
                let cell = self.cell();
                // Writes wrap inside a page, reads span the array.
                let page = self.model.page - 1;
                self.address = (self.address & !page) | ((self.address + 1) & page);
                return Some((cell, self.shift));
            }
            (Phase::Read, _) => {}
            (phase, 1..=8) => {
                self.shift = self.shift << 1 | bit;
                match (phase, self.cycle) {
                    (Phase::AddressHigh, 8) => self.address = (u16::from(self.shift) << 8) & last,
                    (Phase::AddressLow, 8) => self.address |= u16::from(self.shift),
                    _ => {}
                }
            }
            _ => {}
        }
        None
    }

    // Direct chips keep the original five-byte snapshot layout.
    fn state_bytes(&self) -> usize {
        match self.model.addressing {
            Addressing::Direct => 5,
            _ => 7,
        }
    }

    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        let [high, low] = self.address.to_be_bytes();
        w.bytes(&[self.phase as u8, self.pins, self.cycle, low, self.shift])?;
        if self.model.addressing != Addressing::Direct {
            w.bytes(&[high, self.block])?;
        }
        Ok(())
    }

    fn decode(&self, r: &mut Reader<'_>) -> Result<Self> {
        let [phase, pins, cycle, low, shift]: [u8; 5] = r.read()?;
        let [high, block]: [u8; 2] = if self.model.addressing == Addressing::Direct {
            [0; 2]
        } else {
            r.read()?
        };
        let address = u16::from_be_bytes([high, low]);
        let reachable = |phase| match phase {
            Phase::AddressHigh => self.model.addressing == Addressing::Wide,
            Phase::AddressLow => self.model.addressing != Addressing::Direct,
            _ => true,
        };
        match PHASES.get(usize::from(phase)) {
            Some(&phase)
                if reachable(phase)
                    && pins <= 3
                    && cycle <= 9
                    && usize::from(address) < self.model.size
                    && (block == 0 || self.model.addressing == Addressing::Block && block < 8) =>
            {
                Ok(Self {
                    model: self.model,
                    phase,
                    pins,
                    cycle,
                    address,
                    block,
                    shift,
                })
            }
            _ => Err(Error::new(r.position(), Kind::Invariant("I2C state"))),
        }
    }
}

/// How a cartridge connects its EEPROM to the 68000 bus.
#[derive(Clone, Copy, PartialEq)]
pub enum Wiring {
    /// 171-5878 and relatives: SCL on D1, SDA on D0.
    Sega,
    /// P10003 and P10004: SCL on D6, SDA on D7.
    Ea,
    /// 670120: SCL and data out share D1, data in is D0. Neither write
    /// strobe is decoded, so both byte lanes reach the chip.
    Acclaim16,
    /// 670125 and 670127: each byte lane latches its own line from D0. A
    /// word write instead selects ROM or the serial port for reads.
    Acclaim32,
    /// Codemasters SRJCV2: SCL on D1 and SDA on D0 of either byte lane at
    /// $300000, data out on D7 at $380000.
    Codemasters,
}

#[derive(Clone, Copy)]
pub struct Port {
    chip: Chip,
    wiring: Wiring,
    // Acclaim 32M reads see ROM until software selects the port.
    selected: bool,
}

impl Port {
    pub const fn new(wiring: Wiring, model: Model) -> Self {
        Self {
            chip: Chip::new(model),
            wiring,
            selected: !matches!(wiring, Wiring::Acclaim32),
        }
    }

    pub fn size(&self) -> usize {
        self.chip.model.size
    }

    fn decodes(&self, addr: u32) -> bool {
        match self.wiring {
            Wiring::Acclaim32 => (0x200000..0x300000).contains(&addr),
            Wiring::Codemasters => (0x300000..0x380000).contains(&addr),
            _ => (0x200000..0x400000).contains(&addr),
        }
    }

    /// Whether reads at this address reach the port instead of ROM.
    pub fn reads(&self, addr: u32) -> bool {
        match self.wiring {
            Wiring::Codemasters => (0x380000..0x400000).contains(&addr),
            _ => self.selected && self.decodes(addr),
        }
    }

    pub fn read(&self, addr: u32, save: &[u8]) -> u8 {
        if addr & 1 == 0 {
            return 0;
        }
        let out = match self.wiring {
            Wiring::Sega | Wiring::Acclaim32 => 0,
            Wiring::Acclaim16 => 1,
            Wiring::Ea | Wiring::Codemasters => 7,
        };
        self.chip.read(save) << out
    }

    pub fn write8(&mut self, addr: u32, value: u8) -> Option<(usize, u8)> {
        if !self.decodes(addr) {
            return None;
        }
        let odd = addr & 1 != 0;
        let pins = match self.wiring {
            Wiring::Acclaim32 if odd => (self.chip.pins & 2) | (value & 1),
            Wiring::Acclaim32 => (self.chip.pins & 1) | ((value & 1) << 1),
            Wiring::Sega | Wiring::Ea if !odd => return None,
            Wiring::Ea => ((value >> 5) & 2) | (value >> 7),
            Wiring::Sega | Wiring::Acclaim16 | Wiring::Codemasters => value,
        };
        self.chip.drive(pins)
    }

    /// On Acclaim 32M boards a word write banks the port over ROM. GX's reset
    /// restores the ROM pointers but not that handler, so the bank persists.
    pub fn write16(&mut self, addr: u32, value: u16) -> Option<(usize, u8)> {
        if self.wiring == Wiring::Acclaim32 {
            if self.decodes(addr) {
                self.selected = value & 1 == 0;
            }
            return None;
        }
        self.write8(addr | 1, value as u8)
    }

    pub fn state_bytes(&self) -> usize {
        self.chip.state_bytes() + usize::from(self.wiring == Wiring::Acclaim32)
    }

    pub fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        self.chip.encode(w)?;
        if self.wiring == Wiring::Acclaim32 {
            w.write(&self.selected)?;
        }
        Ok(())
    }

    /// Read a snapshot of this same board without changing it.
    pub fn decode(&self, r: &mut Reader<'_>) -> Result<Self> {
        let chip = self.chip.decode(r)?;
        let selected = if self.wiring == Wiring::Acclaim32 {
            r.read()?
        } else {
            true
        };
        Ok(Self {
            chip,
            wiring: self.wiring,
            selected,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_ack_wraps_the_array_and_nack_requires_stop() {
        let mut chip = Chip::new(Model::X24C01);
        let mut save = [0xff; 128];
        save[127] = 0xba;
        save[0] = 0x58;
        let clock = |chip: &mut Chip, bit| {
            chip.drive(bit);
            assert!(chip.drive(2 | bit).is_none());
            chip.read(&save)
        };
        chip.drive(2);
        for _ in 0..8 {
            // address 127, read
            clock(&mut chip, 1);
        }
        assert_eq!(clock(&mut chip, 1), 0);
        for (expected, ack) in [(0xba, 0), (0x58, 1)] {
            let byte = (0..8).fold(0, |v, _| v << 1 | clock(&mut chip, 1));
            assert_eq!(byte, expected);
            clock(&mut chip, ack);
        }
        assert_eq!(chip.read(&save), 0);
        chip.drive(2);
        assert!(chip.phase == Phase::WaitStop);
        chip.drive(3);
        assert!(chip.phase == Phase::Idle);
        assert_eq!(chip.read(&save), 0);
    }

    #[test]
    fn invalid_protocol_fields_are_rejected_before_resume() {
        let rejects = |model, index: usize, bad| {
            let chip = Chip::new(model);
            let mut state = [0; 7];
            let state = &mut state[..chip.state_bytes()];
            assert!(chip.decode(&mut Reader::new(state)).is_ok());
            state[index] = bad;
            assert!(chip.decode(&mut Reader::new(state)).is_err());
        };
        for (index, bad) in [5, 4, 10, 128].into_iter().enumerate() {
            rejects(Model::X24C01, index, bad);
        }
        for (index, bad) in [(0, 5), (0, 7), (5, 2), (6, 8)] {
            rejects(Model::C24C04, index, bad);
        }
        for (index, bad) in [(5, 32), (6, 1)] {
            rejects(Model::C24C65, index, bad);
        }
    }
}
