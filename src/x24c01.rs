//! Sega I²C boards, GX 51348f6 core/cart_hw/eeprom_i2c.c (mode 1).
//! Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Command,
    Read,
    Write,
    WaitStop,
}

#[derive(Clone, Copy)]
pub struct X24c01 {
    phase: Phase,
    pins: u8,
    // Falling SCL selects a bit (1..8) or ACK (9); rising SCL samples it.
    cycle: u8,
    address: u8,
    shift: u8,
}

impl X24c01 {
    pub const NEW: Self = Self {
        phase: Phase::Idle,
        pins: 3,
        cycle: 0,
        address: 0,
        shift: 0,
    };

    pub fn read(&self, save: &[u8]) -> u8 {
        match (self.phase, self.cycle) {
            (Phase::Read, 1..=8) => (save[self.address as usize] >> (8 - self.cycle)) & 1,
            // GX keeps cycle nine asserted through NACK and STOP until START.
            (phase, 9) if phase != Phase::Read => 0,
            _ => self.pins & 1,
        }
    }

    /// Return a byte to commit only on the write acknowledgement clock.
    pub fn drive(&mut self, value: u8) -> Option<(usize, u8)> {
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
                    if self.phase == Phase::Command {
                        self.address = self.shift >> 1;
                        self.phase = if self.shift & 1 == 0 {
                            Phase::Write
                        } else {
                            Phase::Read
                        };
                    }
                    self.cycle = 0;
                }
                self.cycle += 1;
            }
            (0..=1, 2..=3) => return self.sample(self.pins & 1),
            _ => {}
        }
        None
    }

    fn sample(&mut self, bit: u8) -> Option<(usize, u8)> {
        match (self.phase, self.cycle) {
            (Phase::Command | Phase::Write, 1..=8) => self.shift = self.shift << 1 | bit,
            (Phase::Write, 9) => {
                let cell = self.address;
                // Writes wrap inside a four-byte page, reads span the array.
                self.address = (cell & !3) | ((cell + 1) & 3);
                return Some((cell as usize, self.shift));
            }
            (Phase::Read, 9) if bit == 0 => self.address = (self.address + 1) & 127,
            (Phase::Read, 9) => self.phase = Phase::WaitStop,
            _ => {}
        }
        None
    }
}

impl State for X24c01 {
    const SIZE: usize = 5;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.bytes(&[
            self.phase as u8,
            self.pins,
            self.cycle,
            self.address,
            self.shift,
        ])
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let [phase, pins, cycle, address, shift]: [u8; 5] = r.read()?;
        let phases = [
            Phase::Idle,
            Phase::Command,
            Phase::Read,
            Phase::Write,
            Phase::WaitStop,
        ];
        if phase as usize >= phases.len() || pins > 3 || cycle > 9 || address > 127 {
            return Err(Error::new(r.position(), Kind::Invariant("X24C01 state")));
        }
        Ok(Self {
            phase: phases[phase as usize],
            pins,
            cycle,
            address,
            shift,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_ack_wraps_the_array_and_nack_requires_stop() {
        let mut chip = X24c01::NEW;
        let mut save = [0xff; 128];
        save[127] = 0xba;
        save[0] = 0x58;
        let clock = |chip: &mut X24c01, bit| {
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
        for (index, bad) in [5, 4, 10, 128].into_iter().enumerate() {
            let mut state = [0; X24c01::SIZE];
            state[index] = bad;
            assert!(X24c01::decode(&mut Reader::new(&state)).is_err());
        }
    }
}
