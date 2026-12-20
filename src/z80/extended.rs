//! ED instructions. Rust port with changes; credits and terms in ../z80.rs.

use super::alu::{sz, szp};
use super::*;

impl Z80 {
    pub(super) fn extended(&mut self, bus: &mut impl Bus, op: u8) {
        #[cfg(all(test, feature = "cpu-toolkit"))]
        bus.stock_decode();
        if op & 0xe4 == 0xa0 {
            self.block(bus, op);
            return;
        }
        // Undefined ED opcodes consume the two fetches and do nothing else.
        if !(0x40..0x80).contains(&op) {
            return;
        }
        let y = (op >> 3) & 7;
        let odd = y & 1 != 0;
        match op & 7 {
            0 | 1 => self.register_port(bus, y, op & 1 != 0),
            2 => {
                self.wait(7);
                let rhs = *self.pair_mut(y >> 1, Index::Hl);
                self.hl = self.add_word(self.hl, rhs, true, !odd);
            }
            3 => self.transfer_word(bus, y >> 1, Index::Hl, odd),
            4 => {
                let old = std::mem::take(&mut self.a);
                self.alu(2, old);
            }
            5 => {
                self.ret(bus);
                self.iff1 = self.iff2;
            }
            6 => self.im = [0, 0, 1, 2][usize::from(y & 3)],
            _ => self.special(bus, y),
        }
    }

    pub(super) fn register_port(&mut self, bus: &mut impl Bus, reg: u8, output: bool) {
        self.wait(4);
        if reg == 7 {
            self.wz = self.bc.wrapping_add(1);
        }
        if !output {
            let value = bus.input(self.ticks, self.bc);
            self.f = (self.f & C) | szp(value);
            if reg != 6 {
                self.set_reg(reg, Index::Hl, value);
            }
        } else {
            let value = if reg == 6 {
                0
            } else {
                self.reg(reg, Index::Hl)
            };
            bus.output(self.ticks, self.bc, value);
        }
    }

    pub(super) fn rotate_digits(&mut self, bus: &mut impl Bus, left: bool) {
        let old = self.read(bus, self.hl);
        self.wz = self.hl.wrapping_add(1);
        let (mem, low) = if !left {
            ((old >> 4) | (self.a << 4), old & 15)
        } else {
            ((old << 4) | (self.a & 15), old >> 4)
        };
        self.wait(4);
        self.write(bus, self.hl, mem);
        self.a = (self.a & 0xf0) | low;
        self.f = (self.f & C) | szp(self.a);
    }

    fn special(&mut self, bus: &mut impl Bus, y: u8) {
        if y < 4 {
            self.wait(1);
        }
        match y {
            0 => self.i = self.a,
            1 => self.r = self.a,
            2 | 3 => {
                self.a = if y == 2 { self.i } else { self.r };
                self.f = (self.f & C) | sz(self.a) | if self.iff2 { PV } else { 0 };
            }
            4 | 5 => self.rotate_digits(bus, y == 5),
            _ => (),
        }
    }

    fn block(&mut self, bus: &mut impl Bus, op: u8) {
        let delta = if op & 8 == 0 { 1 } else { -1 };
        let more = if op & 2 == 0 {
            self.block_memory(bus, delta, op & 1 != 0)
        } else {
            self.block_io(bus, delta, op & 1 != 0)
        };
        self.hl = self.hl.wrapping_add_signed(delta);
        if more && op & 0x10 != 0 {
            // Refetch ED and the opcode next step, leaving an IRQ boundary.
            self.pc = self.pc.wrapping_sub(2);
            if op & 2 == 0 {
                self.wz = self.pc.wrapping_add(1);
            }
            self.wait(5);
        }
    }

    pub(super) fn block_memory(&mut self, bus: &mut impl Bus, delta: i16, compare: bool) -> bool {
        let value = self.read(bus, self.hl);
        self.bc = self.bc.wrapping_sub(1);
        let bits = if compare {
            self.wait(5);
            self.wz = self.wz.wrapping_add_signed(delta);
            let diff = self.a.wrapping_sub(value);
            let half = (diff ^ self.a ^ value) & H;
            self.f = (self.f & C) | N | half | (sz(diff) & (S | Z));
            diff.wrapping_sub(half >> 4)
        } else {
            self.write(bus, self.de, value);
            self.wait(2);
            self.de = self.de.wrapping_add_signed(delta);
            self.f &= S | Z | C;
            self.a.wrapping_add(value)
        };
        self.f |= (bits & 8) | ((bits & 2) << 4);
        if self.bc != 0 {
            self.f |= PV;
        }
        self.bc != 0 && (!compare || self.f & Z == 0)
    }

    pub(super) fn block_io(&mut self, bus: &mut impl Bus, delta: i16, output: bool) -> bool {
        let next_bc = self.bc.wrapping_sub(0x100);
        let (value, addend) = if output {
            self.wait(1);
            let value = self.read(bus, self.hl);
            self.wait(4);
            self.wz = next_bc.wrapping_add_signed(delta);
            bus.output(self.ticks, next_bc, value);
            (value, self.hl.wrapping_add_signed(delta) as u8)
        } else {
            // GX samples INI/IND at T16 and charges another four T-states
            // before the memory write (including the repeating variants).
            self.wait(8);
            let value = bus.input(self.ticks, self.bc);
            self.wz = self.bc.wrapping_add_signed(delta);
            self.wait(1);
            self.write(bus, self.hl, value);
            (value, self.wz as u8)
        };
        self.bc = next_bc;
        let b = (next_bc >> 8) as u8;
        let (sum, carry) = value.overflowing_add(addend);
        self.f = sz(b) | ((value & S) >> 6) | (szp((sum & 7) ^ b) & PV);
        if carry {
            self.f |= H | C;
        }
        b != 0
    }
}
