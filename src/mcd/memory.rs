//! Program and word RAM as each CPU sees them, from GX scd.c. See the parent
//! module for its license.
use super::{BIOS_BYTES, Io, PRG_BYTES, WORD_BYTES};

/// Where a byte of one half of word RAM is in the whole. The halves hold
/// alternate words.
fn half(bank: usize, a: usize) -> usize {
    ((a & 0x1fffe) << 1) | (bank << 1) | (a & 1)
}

/// The address in the main CPU's half behind its view of that half as tiles,
/// which reads bitmaps stored line by line in the order that VRAM needs them:
/// down each tile, then the next tile down. The columns are 256 lines high at
/// first and get shorter towards the end.
fn cell(a: usize) -> usize {
    let i = (a >> 2) & 0x7fff;
    let (height, base) = match i {
        0..0x4000 => (5, 0),
        0x4000..0x6000 => (4, 0x10000),
        0x6000..0x7000 => (3, 0x18000),
        0x7000..0x7800 => (2, 0x1c000),
        _ => (2, 0x1e000),
    };
    let line = i & 7;
    let row = (i >> 3) & ((1 << height) - 1);
    let column = (i >> (3 + height)) & 63;
    base | (row << 11) | (line << 8) | (column << 2) | (a & 3)
}

/// Store a pixel under the gate array's priority mode.
pub(super) fn blend(mode: u8, old: u8, new: u8) -> u8 {
    let nibble = |mask: u8| {
        let keep = match (mode >> 3) & 3 {
            1 => old & mask != 0,
            2 => new & mask == 0,
            3 => true,
            _ => false,
        };
        mask & if keep { old } else { new }
    };
    nibble(0xf0) | nibble(0x0f)
}

pub(super) fn word(memory: &[u8], a: usize) -> u16 {
    u16::from_be_bytes([memory[a & !1], memory[a | 1]])
}

fn set_word(memory: &mut [u8], a: usize, value: u16) {
    memory[a & !1..=a | 1].copy_from_slice(&value.to_be_bytes());
}

impl Io {
    fn main_bank(&self) -> usize {
        usize::from(self.gate.returned())
    }

    /// The address in word RAM behind a main CPU address, if it has access.
    fn main_word(&self, a: u32) -> Option<usize> {
        let a = a as usize & (WORD_BYTES - 1);
        if !self.gate.split() {
            self.gate.returned().then_some(a)
        } else if a < 0x20000 {
            Some(half(self.main_bank(), a))
        } else {
            Some(half(self.main_bank(), cell(a)))
        }
    }

    /// The address in program RAM behind the main CPU's window, if it holds
    /// the sub CPU's bus.
    fn main_prg(&self, a: u32) -> Option<usize> {
        let bank = usize::from(self.gate.get8(3) >> 6);
        (self.gate.get8(1) & 2 != 0).then_some((bank << 17) | (a as usize & 0x1ffff))
    }

    /// Read memory below $800000 for the main CPU, or the VDP.
    pub fn main_peek(&self, a: u32) -> Option<u16> {
        match a >> 20 {
            0..2 if a & 0x20000 == 0 => Some(word(&self.bios, a as usize & (BIOS_BYTES - 1))),
            0..2 => Some(word(&self.prg[..], self.main_prg(a)?)),
            2..4 => Some(word(&self.word[..], self.main_word(a)?)),
            _ => Some(0xff00 | u16::from(self.cartridge_read(a | 1))),
        }
    }

    pub fn main_poke8(&mut self, a: u32, value: u8) {
        match a >> 20 {
            0..2 if a & 0x20000 != 0 => {
                if let Some(i) = self.main_prg(a) {
                    self.prg[i] = value;
                }
            }
            0..2 => (),
            2..4 => {
                if let Some(i) = self.main_word(a) {
                    self.word[i] = value;
                }
            }
            _ => self.cartridge_write(a, value),
        }
    }

    pub fn main_poke(&mut self, a: u32, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.main_poke8(a & !1, high);
        self.main_poke8(a | 1, low);
    }

    /// The address in word RAM behind the sub CPU's linear views of it.
    fn sub_word(&self, a: u32) -> usize {
        if self.gate.split() {
            half(1 - self.main_bank(), a as usize & 0x1ffff)
        } else {
            a as usize & (WORD_BYTES - 1)
        }
    }

    /// Whether the main CPU has all of word RAM.
    pub(super) fn locked(&self) -> bool {
        !self.gate.split() && self.gate.returned()
    }

    /// Read the sub CPU's memory. The caller handles its registers.
    pub(super) fn sub_peek(&self, a: u32) -> Option<u16> {
        match (a >> 16) & 15 {
            0..8 => Some(word(&self.prg[..], a as usize & (PRG_BYTES - 1))),
            8..12 if self.gate.split() => {
                // One pixel in each byte.
                let pixels = self.word[self.sub_word(a >> 1)];
                Some(u16::from(pixels >> 4) << 8 | u16::from(pixels & 15))
            }
            8..12 => (!self.locked()).then(|| word(&self.word[..], self.sub_word(a))),
            12 | 13 if self.gate.split() => Some(word(&self.word[..], self.sub_word(a))),
            14 => Some(0xff00 | u16::from(self.save[(a as usize >> 1) & 0x1fff])),
            _ => None,
        }
    }

    /// Whether the sub CPU has to wait to use this address.
    pub(super) fn sub_waits(&self, a: u32) -> bool {
        matches!((a >> 16) & 15, 8..12) && self.locked()
    }

    fn protected(&self, a: usize) -> bool {
        a < usize::from(self.gate.get8(2)) << 9
    }

    fn sub_pixels(&mut self, a: u32, new: impl Fn(u8) -> u8) {
        let i = self.sub_word(a >> 1);
        let old = self.word[i];
        self.word[i] = blend(self.gate.get8(3), old, new(old));
    }

    pub(super) fn sub_poke8(&mut self, a: u32, value: u8) {
        match (a >> 16) & 15 {
            0..8 => {
                let i = a as usize & (PRG_BYTES - 1);
                if !self.protected(i) {
                    self.prg[i] = value;
                }
            }
            8..12 if self.gate.split() => self.sub_pixels(a, |old| {
                if a & 1 != 0 {
                    (old & 0xf0) | (value & 15)
                } else {
                    (value << 4) | (old & 15)
                }
            }),
            8..12 => {
                let i = self.sub_word(a);
                self.word[i] = value;
            }
            12 | 13 if self.gate.split() => {
                let i = self.sub_word(a);
                self.word[i] = value;
            }
            14 if a & 1 != 0 => self.store_save((a as usize >> 1) & 0x1fff, value),
            _ => (),
        }
    }

    pub(super) fn sub_poke(&mut self, a: u32, value: u16) {
        match (a >> 16) & 15 {
            0..8 => {
                let i = a as usize & (PRG_BYTES - 1);
                if !self.protected(i) {
                    set_word(&mut self.prg[..], i, value);
                }
            }
            8..12 if self.gate.split() => {
                self.sub_pixels(a, |_| ((value >> 4) & 0xf0) as u8 | (value & 15) as u8);
            }
            8..12 => {
                let i = self.sub_word(a);
                set_word(&mut self.word[..], i, value);
            }
            12 | 13 if self.gate.split() => {
                let i = self.sub_word(a);
                set_word(&mut self.word[..], i, value);
            }
            14 => self.store_save((a as usize >> 1) & 0x1fff, value as u8),
            _ => (),
        }
    }

    /// Where a word of a data transfer goes in the sub CPU's word RAM.
    pub(super) fn transfer_word(&mut self, bank: Option<usize>, a: usize, value: [u8; 2]) {
        let i = match bank {
            Some(bank) => half(bank, a & 0x1fffe),
            None => a & (WORD_BYTES - 2),
        };
        self.word[i..i + 2].copy_from_slice(&value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_are_alternate_words() {
        assert_eq!(half(0, 0), 0);
        assert_eq!(half(1, 1), 3);
        assert_eq!(half(0, 2), 4);
        assert_eq!(half(1, 0x1ffff), WORD_BYTES - 1);
    }

    #[test]
    fn tiles_read_down_a_bitmap() {
        // Each tile is eight lines of four bytes, 256 bytes apart.
        assert_eq!(cell(0x20000), 0);
        assert_eq!(cell(0x20004), 0x100);
        assert_eq!(cell(0x20020), 0x800);
        assert_eq!(cell(0x20400), 4);
        let mut seen = vec![false; 0x20000];
        for a in 0..0x20000 {
            assert!(!std::mem::replace(&mut seen[cell(a)], true));
        }
    }

    #[test]
    fn priority_modes_keep_or_replace_pixels() {
        assert_eq!(blend(0, 0x12, 0x30), 0x30);
        assert_eq!(blend(8, 0x02, 0x34), 0x32);
        assert_eq!(blend(16, 0x12, 0x30), 0x32);
        assert_eq!(blend(24, 0x12, 0x30), 0x12);
    }
}
