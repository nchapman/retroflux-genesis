//! Arithmetic and rotates. Rust port with changes; credits and terms in ../z80.rs.

use super::*;

pub(super) const BYTE_HALF: u8 = 0x0f;

pub(super) fn sz(value: u8) -> u8 {
    if value == 0 { Z } else { value & (S | XY) }
}

pub(super) fn parity(value: u8) -> u8 {
    u8::from(value.count_ones().is_multiple_of(2)) * PV
}

pub(super) fn szp(value: u8) -> u8 {
    sz(value) | parity(value)
}

impl Z80 {
    pub(super) fn accumulator(&mut self, op: u8) {
        match op {
            0..=3 => {
                let (result, carry) = self.shift(op, self.a);
                self.a = result;
                self.f = (self.f & (S | Z | PV)) | (result & XY) | carry;
            }
            4 => {
                let old = self.a;
                let mut correction = if self.f & H != 0 || old & 15 > 9 {
                    6
                } else {
                    0
                };
                if self.f & C != 0 || old > 0x99 {
                    correction |= 0x60;
                }
                self.a = if self.f & N != 0 {
                    old.wrapping_sub(correction)
                } else {
                    old.wrapping_add(correction)
                };
                self.f =
                    (self.f & (C | N)) | u8::from(old > 0x99) | ((old ^ self.a) & H) | szp(self.a);
            }
            5 => {
                self.a = !self.a;
                self.f = (self.f & (S | Z | PV | C)) | (self.a & XY) | H | N;
            }
            _ => {
                let carry = if op == 7 && self.f & C != 0 { H } else { C };
                self.f = (self.f & (S | Z | PV | XY)) | (self.a & XY) | carry;
            }
        }
    }

    pub(super) fn rotate(&mut self, op: u8, value: u8) -> u8 {
        let (result, carry) = self.shift(op, value);
        self.f = szp(result) | carry;
        result
    }

    // Accumulator rotates preserve S/Z/PV; CB operations recompute them.
    fn shift(&self, op: u8, value: u8) -> (u8, u8) {
        let carry = if op & 1 == 0 { value >> 7 } else { value & C };
        let result = match op {
            0 => value.rotate_left(1),
            1 => value.rotate_right(1),
            2 => (value << 1) | (self.f & C),
            3 => (value >> 1) | ((self.f & C) << 7),
            4 => value << 1,
            5 => (value >> 1) | (value & S),
            6 => (value << 1) | 1, // Undocumented SLL inserts a one.
            _ => value >> 1,
        };
        (result, carry)
    }
}
