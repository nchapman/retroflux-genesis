//! Arithmetic and CB groups. Rust port with changes; credits and terms in ../z80.rs.

use super::*;

pub(super) fn sz(value: u8) -> u8 {
    if value == 0 { Z } else { value & (S | XY) }
}

pub(super) fn szp(value: u8) -> u8 {
    sz(value)
        | if value.count_ones().is_multiple_of(2) {
            PV
        } else {
            0
        }
}

impl Z80 {
    pub(super) fn inc_dec(&mut self, value: u8, dec: bool) -> u8 {
        let result = value.wrapping_add_signed(if dec { -1 } else { 1 });
        self.f = (self.f & C) | sz(result) | ((value ^ result) & H);
        if dec {
            self.f |= N;
        }
        if result == if dec { 0x7f } else { 0x80 } {
            self.f |= PV;
        }
        result
    }

    pub(super) fn alu(&mut self, op: u8, rhs: u8) {
        if matches!(op, 4..=6) {
            self.a = match op {
                4 => self.a & rhs,
                5 => self.a ^ rhs,
                _ => self.a | rhs,
            };
            self.f = szp(self.a) | if op == 4 { H } else { 0 };
            return;
        }
        let carry = i16::from(if matches!(op, 1 | 3) { self.f & C } else { 0 });
        let a = self.a;
        let sub = op >= 2;
        let wide = if sub {
            i16::from(a) - i16::from(rhs) - carry
        } else {
            i16::from(a) + i16::from(rhs) + carry
        };
        let result = wide as u8;
        let overflow = (a ^ result) & (a ^ rhs ^ if sub { 0 } else { S });
        self.f = sz(result)
            | ((a ^ rhs ^ result) & H)
            | ((overflow & S) >> 5)
            | ((wide >> 8) as u8 & C)
            | if sub { N } else { 0 };
        if op == 7 {
            // CP takes the undocumented bits from the operand, not the difference.
            self.f = (self.f & !XY) | (rhs & XY);
        } else {
            self.a = result;
        }
    }

    pub(super) fn add_word(&mut self, lhs: u16, rhs: u16, with_carry: bool, sub: bool) -> u16 {
        self.wz = lhs.wrapping_add(1);
        let carry = if with_carry { i32::from(self.f & C) } else { 0 };
        let wide = if sub {
            i32::from(lhs) - i32::from(rhs) - carry
        } else {
            i32::from(lhs) + i32::from(rhs) + carry
        };
        let result = wide as u16;
        let high = (result >> 8) as u8;
        let mut flags =
            (high & XY) | (((lhs ^ rhs ^ result) >> 8) as u8 & H) | ((wide >> 16) as u8 & C);
        if with_carry {
            let overflow = (lhs ^ result) & (lhs ^ rhs ^ if sub { 0 } else { 0x8000 });
            flags |= (high & S) | ((overflow >> 13) as u8 & PV);
            if result == 0 {
                flags |= Z;
            }
            if sub {
                flags |= N;
            }
        } else {
            flags |= self.f & (S | Z | PV);
        }
        self.f = flags;
        result
    }

    pub(super) fn accumulator(&mut self, op: u8) {
        match op {
            0..=3 => {
                let keep = self.f & (S | Z | PV);
                self.a = self.rotate(op, self.a);
                self.f = keep | (self.f & (XY | C));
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
        let carry = if op & 1 == 0 { value >> 7 } else { value & C };
        let result = match op {
            0 => value.rotate_left(1),
            1 => value.rotate_right(1),
            2 => (value << 1) | (self.f & C),
            3 => (value >> 1) | (self.f << 7),
            4 => value << 1,
            5 => (value >> 1) | (value & S),
            6 => (value << 1) | 1,
            _ => value >> 1,
        };
        self.f = szp(result) | carry;
        result
    }

    pub(super) fn bit_op(&mut self, bus: &mut impl Bus, op: u8, indexed: Option<u16>) {
        #[cfg(all(test, feature = "cpu-toolkit"))]
        bus.stock_decode();
        let reg = op & 7;
        let bit = (op >> 3) & 7;
        let addr = indexed.or_else(|| (reg == 6).then_some(self.hl));
        let value = if let Some(addr) = addr {
            // GX samples memory-mapped status after charging the CB cycle.
            self.wait(1);
            self.read(bus, addr)
        } else {
            self.reg(reg, Index::Hl)
        };
        let mask = 1 << bit;
        let result = match op >> 6 {
            0 => self.rotate(bit, value),
            1 => {
                let xy = if addr.is_some() {
                    (self.wz >> 8) as u8
                } else {
                    value
                };
                self.f = (self.f & C) | H | (xy & XY) | (value & mask & S);
                if value & mask == 0 {
                    self.f |= Z | PV;
                }
                return;
            }
            2 => value & !mask,
            _ => value | mask,
        };
        // Indexed forms with z != 6 write both memory and an unprefixed register.
        if let Some(addr) = addr {
            self.write(bus, addr, result);
        }
        if reg != 6 {
            self.set_reg(reg, Index::Hl, result);
        }
    }
}
