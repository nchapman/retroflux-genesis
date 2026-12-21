//! Base, DD and FD operands. Rust port with changes; credits and terms in ../z80.rs.

use super::*;

impl Z80 {
    // GX charges an additional T-state for operations on IXH/IXL/IYH/IYL.
    pub(super) fn index_half_delay(&mut self, index: Index, dst: u8, src: u8) {
        if index != Index::Hl && (matches!(dst, 4 | 5) || matches!(src, 4 | 5)) {
            self.wait(1);
        }
    }

    pub(super) fn operand_addr(&mut self, bus: &mut impl Bus, index: Index, delay: u64) -> u16 {
        if index == Index::Hl {
            return self.hl;
        }
        let addr = self.displaced(bus, index);
        self.wait(delay);
        addr
    }

    pub(super) fn transfer_word(&mut self, bus: &mut impl Bus, pair: u8, index: Index, load: bool) {
        let addr = self.word(bus);
        self.wz = addr.wrapping_add(1);
        if load {
            *self.pair_mut(pair, index) = self.read_word(bus, addr);
        } else {
            let value = *self.pair_mut(pair, index);
            self.write_word(bus, addr, value);
        }
    }

    pub(super) fn condition(&self, code: u8) -> bool {
        let flag = [Z, C, PV, S][usize::from(code >> 1)];
        (self.f & flag != 0) == (code & 1 != 0)
    }

    pub(super) fn ret(&mut self, bus: &mut impl Bus) {
        self.pc = self.pop(bus);
        self.wz = self.pc;
    }

    pub(super) fn transfer_a(&mut self, bus: &mut impl Bus, addr: u16, load: bool) {
        if load {
            self.a = self.read(bus, addr);
            self.wz = addr.wrapping_add(1);
        } else {
            self.write(bus, addr, self.a);
            self.wz = u16::from_be_bytes([self.a, (addr as u8).wrapping_add(1)]);
        }
    }

    pub(super) fn immediate_port(&mut self, bus: &mut impl Bus, input: bool) {
        let low = self.byte(bus);
        let port = u16::from_be_bytes([self.a, low]);
        self.wait(4);
        if !input {
            bus.output(self.ticks, port, self.a);
            self.wz = u16::from_be_bytes([self.a, low.wrapping_add(1)]);
        } else {
            self.a = bus.input(self.ticks, port);
            self.wz = port.wrapping_add(1);
        }
    }
}
