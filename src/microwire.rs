//! Game Gear 93C46 wiring and protocol, GX 51348f6 cart_hw/eeprom_93c.c
//! and sms_cart.c. Copyright (C) 2011–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

// The cartridge header doesn't describe this board. Use the upstream board
// catalog for hardware selection only; the protocol is independent of the ROM.
pub fn installed(rom: &[u8]) -> bool {
    matches!(
        crc32fast::hash(rom),
        0x36eb_cd6d | 0x2da8_e943 | 0x3d8d_0dd6 | 0xbb38_cfd7 | 0x578a_8a38
    )
}

#[derive(Clone, Copy)]
pub struct Microwire {
    pub enabled: bool,
    writable: bool,
    pins: u8,
    output: u8,
    // 0: wait for start, 1..=8: command, 9..=24: data, 25: wait for deselect.
    bit: u8,
    command: u8,
    shift: u16,
}

impl Microwire {
    pub const NEW: Self = Self {
        enabled: false,
        writable: false,
        pins: 0,
        output: 1,
        bit: 0,
        command: 0,
        shift: 0,
    };

    pub fn read(self) -> u8 {
        (self.pins & 4) | 2 | self.output
    }

    pub fn control(&mut self, value: u8) {
        if value & 0x80 != 0 {
            *self = Self::NEW;
        } else {
            self.enabled = value & 8 != 0;
        }
    }

    pub fn drive(&mut self, value: u8, save: &mut [u8]) {
        if value & 4 == 0 {
            self.bit = 0;
            self.output = 1;
        } else if value & 2 != 0 && self.pins & 2 == 0 {
            self.clock(value & 1, save);
        }
        self.pins = value & 6;
    }

    fn clock(&mut self, input: u8, save: &mut [u8]) {
        match self.bit {
            0 => {
                self.bit = input;
                self.command = 0;
            }
            1..=8 => {
                self.command = (self.command << 1) | input;
                self.bit += 1;
                if self.bit == 9 {
                    self.begin(save);
                }
            }
            9..=24 if self.command >> 6 == 2 => {
                self.output = (self.shift >> 15) as u8;
                self.shift <<= 1;
                self.bit += 1;
                if self.bit == 25 {
                    self.command = 0x80 | ((self.command + 1) & 63);
                    self.load(save);
                }
            }
            9..=24 => {
                self.shift = (self.shift << 1) | u16::from(input);
                self.bit += 1;
                if self.bit == 25 {
                    self.store(save);
                }
            }
            _ => {}
        }
    }

    fn begin(&mut self, save: &mut [u8]) {
        self.shift = 0;
        match self.command {
            0x10..=0x1f | 0x40..=0x7f => return,
            0x80..=0xbf => {
                self.output = 0;
                self.load(save);
                return;
            }
            0x20..=0x2f | 0xc0..=0xff => {
                self.shift = 0xffff;
                self.store(save);
            }
            _ => self.writable = self.command & 0x10 != 0,
        }
        self.bit = 25;
    }

    fn offset(self) -> usize {
        2 * usize::from(self.command & 63)
    }

    fn load(&mut self, save: &[u8]) {
        let i = self.offset();
        self.shift = u16::from_le_bytes([save[i], save[i + 1]]);
        self.bit = 9;
    }

    fn store(self, save: &mut [u8]) {
        if !self.writable {
            return;
        }
        let words = save[..128].as_chunks_mut::<2>().0;
        if self.command & 0x40 == 0 {
            words.fill(self.shift.to_le_bytes());
        } else {
            words[self.offset() / 2] = self.shift.to_le_bytes();
        }
    }
}

impl State for Microwire {
    const SIZE: usize = 8;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.enabled)?;
        w.write(&self.writable)?;
        w.bytes(&[self.pins, self.output, self.bit, self.command])?;
        w.write(&self.shift)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let enabled = r.read()?;
        let writable = r.read()?;
        let [pins, output, bit, command]: [u8; 4] = r.read()?;
        if pins & !6 != 0 || output > 1 || bit > 25 {
            return Err(Error::new(r.position(), Kind::Invariant("93C46 lines")));
        }
        Ok(Self {
            enabled,
            writable,
            pins,
            output,
            bit,
            command,
            shift: r.read()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(chip: &mut Microwire, save: &mut [u8], value: u32, bits: u32) -> u32 {
        let mut result = 0;
        for i in (0..bits).rev() {
            let bit = ((value >> i) & 1) as u8;
            chip.drive(4 | bit, save);
            chip.drive(6 | bit, save);
            result = (result << 1) | u32::from(chip.read() & 1);
        }
        result
    }

    #[test]
    fn write_protection_and_sequential_reads_wrap_at_word_63() {
        let mut chip = Microwire::NEW;
        let mut save = [0xff; 128];
        for (command, expected) in [(0x100, 0xffff), (0x130, 0x1234)] {
            chip.drive(0, &mut save);
            send(&mut chip, &mut save, command, 9);
            chip.drive(0, &mut save);
            send(&mut chip, &mut save, 0x17f_1234, 25);
            chip.drive(0, &mut save);
            send(&mut chip, &mut save, 0x1bf, 9);
            assert_eq!(chip.read(), 6);
            assert_eq!(send(&mut chip, &mut save, 0, 32), expected << 16 | 0xffff);
        }
    }

    #[test]
    fn bulk_operations_and_single_erase_respect_the_eeprom_extent() {
        let mut chip = Microwire::NEW;
        let mut save = [0; 130];
        send(&mut chip, &mut save, 0x130, 9);
        chip.drive(0, &mut save);
        send(&mut chip, &mut save, 0x110_abcd, 25);
        chip.drive(0, &mut save);
        send(&mut chip, &mut save, 0x1c1, 9);
        assert_eq!(save[..6], [0xcd, 0xab, 0xff, 0xff, 0xcd, 0xab]);
        chip.drive(0, &mut save);
        send(&mut chip, &mut save, 0x120, 9);
        assert_eq!(save[..128], [0xff; 128]);
        assert_eq!(save[128..], [0, 0]);
    }
}
