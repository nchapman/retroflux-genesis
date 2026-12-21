//! ED instructions. Rust port with changes; credits and terms in ../z80.rs.

use super::alu::{BYTE_HALF, parity, sz, szp};
use super::base::Reg;
use super::*;
use retroflux_cpu::Word;

impl Z80 {
    pub(super) fn register_port(&mut self, bus: &mut impl Bus, reg: u8, output: bool) {
        self.wait(4);
        if reg == 7 {
            self.wz = self.bc.wrapping_add(1);
        }
        let reg = Reg::decode(reg);
        if !output {
            let value = bus.input(self.ticks, self.bc);
            self.f = (self.f & C) | szp(value);
            if let Some(reg) = reg {
                reg.write(self, Index::Hl, value);
            }
        } else {
            let value = reg.map_or(0, |reg| reg.read(self, Index::Hl));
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

    // End this step after one iteration. An interrupt must stack the ED
    // address, not the start of any preceding DD/FD chain.
    pub(super) fn repeat_ed(&mut self) {
        self.pc = self.pc.wrapping_sub(2);
        self.wait(5);
    }

    pub(super) fn block_memory(&mut self, bus: &mut impl Bus, delta: i16, compare: bool) -> bool {
        // LDI/LDD and CPI/CPD: T16, before any repeat penalty.
        bus.data_phase(self.ticks.wrapping_add(8 * 15));
        let value = self.read(bus, self.hl);
        self.bc = self.bc.wrapping_sub(1);
        let bits = if compare {
            self.wait(5);
            self.wz = self.wz.wrapping_add_signed(delta);
            let (diff, half_borrow, _) = self.a.sub_with_borrow(value, false, BYTE_HALF);
            self.f = (self.f & C) | N | (u8::from(half_borrow) * H) | (sz(diff) & (S | Z));
            // CPI/CPD source X/Y from the half-borrow-adjusted difference.
            diff.wrapping_sub(u8::from(half_borrow))
        } else {
            self.write(bus, self.de, value);
            self.wait(2);
            self.de = self.de.wrapping_add_signed(delta);
            self.f &= S | Z | C;
            self.a.wrapping_add(value)
        };
        self.hl = self.hl.wrapping_add_signed(delta);
        // Block instructions map bit 1 to Y, not bit 5.
        self.f |= (bits & 8) | ((bits & 2) << 4);
        if self.bc != 0 {
            self.f |= PV;
        }
        self.bc != 0 && (!compare || self.f & Z == 0)
    }

    pub(super) fn block_io(&mut self, bus: &mut impl Bus, delta: i16, output: bool) -> bool {
        let next_bc = self.bc.wrapping_sub(0x100);
        let next_hl = self.hl.wrapping_add_signed(delta);
        let (value, addend) = if output {
            self.wait(1);
            let value = self.read(bus, self.hl);
            self.wait(4);
            self.wz = next_bc.wrapping_add_signed(delta);
            bus.output(self.ticks, next_bc, value);
            (value, next_hl as u8)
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
        self.hl = next_hl;
        self.bc = next_bc;
        let b = (next_bc >> 8) as u8;
        let (sum, carry) = value.overflowing_add(addend);
        self.f = sz(b) | ((value & S) >> 6) | parity((sum & 7) ^ b);
        if carry {
            self.f |= H | C;
        }
        b != 0
    }
}
