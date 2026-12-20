//! Base, DD and FD decoder. Rust port with changes; credits and terms in ../z80.rs.

use super::*;
use std::mem::swap;

impl Z80 {
    pub(super) fn base(&mut self, bus: &mut impl Bus, op: u8, index: Index) {
        #[cfg(all(test, feature = "cpu-toolkit"))]
        bus.stock_decode();
        let y = (op >> 3) & 7;
        let z = op & 7;
        match op {
            0x00..=0x3f => self.low(bus, index, y, z),
            0x76 => self.halted = true,
            0x40..=0x7f if y == 6 || z == 6 => {
                // With a displacement H and L still name the ordinary registers.
                let addr = self.operand_addr(bus, index, 5);
                if y == 6 {
                    self.write(bus, addr, self.reg(z, Index::Hl));
                } else {
                    let value = self.read(bus, addr);
                    self.set_reg(y, Index::Hl, value);
                }
            }
            0x40..=0x7f => {
                self.index_half_delay(index, y, z);
                self.set_reg(y, index, self.reg(z, index));
            }
            0x80..=0xbf => {
                let value = if z == 6 {
                    let addr = self.operand_addr(bus, index, 5);
                    self.read(bus, addr)
                } else {
                    self.index_half_delay(index, z, z);
                    self.reg(z, index)
                };
                self.alu(y, value);
            }
            _ => self.high(bus, op, index, y, z),
        }
    }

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

    fn low(&mut self, bus: &mut impl Bus, index: Index, y: u8, z: u8) {
        let pair = y >> 1;
        let odd = y & 1 != 0;
        match z {
            0 => self.relative(bus, y),
            1 if !odd => *self.pair_mut(pair, index) = self.word(bus),
            1 => {
                self.wait(7);
                let rhs = *self.pair_mut(pair, index);
                let result = self.add_word(self.index(index), rhs, false, false);
                *self.pair_mut(2, index) = result;
            }
            2 if pair == 2 => self.transfer_word(bus, pair, index, odd),
            2 => {
                let addr = match pair {
                    0 => self.bc,
                    1 => self.de,
                    _ => self.word(bus),
                };
                self.transfer_a(bus, addr, odd);
            }
            3 => {
                self.wait(2);
                let target = self.pair_mut(pair, index);
                *target = target.wrapping_add_signed(if odd { -1 } else { 1 });
            }
            4..=6 if y == 6 => {
                let addr = self.operand_addr(bus, index, if z == 6 { 2 } else { 5 });
                let value = if z == 6 {
                    self.byte(bus)
                } else {
                    let old = self.read(bus, addr);
                    self.wait(1);
                    self.inc_dec(old, z == 5)
                };
                self.write(bus, addr, value);
            }
            4..=6 => {
                self.index_half_delay(index, y, y);
                let value = if z == 6 {
                    self.byte(bus)
                } else {
                    self.inc_dec(self.reg(y, index), z == 5)
                };
                self.set_reg(y, index, value);
            }
            _ => self.accumulator(y),
        }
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

    fn relative(&mut self, bus: &mut impl Bus, y: u8) {
        let taken = match y {
            0 => return,
            1 => {
                let old = self.af();
                [self.a, self.f] = self.shadow[0].to_be_bytes();
                self.shadow[0] = old;
                return;
            }
            2 => {
                self.wait(1);
                self.bc = self.bc.wrapping_sub(0x100);
                self.bc >> 8 != 0
            }
            3 => true,
            _ => self.condition(y - 4),
        };
        let offset = self.byte(bus) as i8;
        if taken {
            self.wait(5);
            self.pc = self.pc.wrapping_add_signed(i16::from(offset));
            self.wz = self.pc;
        }
    }

    fn high(&mut self, bus: &mut impl Bus, op: u8, index: Index, y: u8, z: u8) {
        let pair = y >> 1;
        match z {
            0 => {
                self.wait(1);
                if self.condition(y) {
                    self.ret(bus);
                }
            }
            1 if y & 1 == 0 => {
                let value = self.pop(bus);
                if pair == 3 {
                    [self.a, self.f] = value.to_be_bytes();
                } else {
                    *self.pair_mut(pair, index) = value;
                }
            }
            1 => match pair {
                0 => self.ret(bus),
                1 => {
                    swap(&mut self.bc, &mut self.shadow[1]);
                    swap(&mut self.de, &mut self.shadow[2]);
                    swap(&mut self.hl, &mut self.shadow[3]);
                }
                2 => self.pc = self.index(index),
                _ => {
                    self.wait(2);
                    self.sp = self.index(index);
                }
            },
            2 | 4 | 5 if z != 5 || op == 0xcd => {
                self.wz = self.word(bus);
                if op == 0xcd || self.condition(y) {
                    if z != 2 {
                        self.wait(1);
                        self.push(bus, self.pc);
                    }
                    self.pc = self.wz;
                }
            }
            3 => self.misc(bus, index, y),
            5 => {
                self.wait(1);
                let value = if pair == 3 {
                    self.af()
                } else {
                    *self.pair_mut(pair, index)
                };
                self.push(bus, value);
            }
            6 => {
                let value = self.byte(bus);
                self.alu(y, value);
            }
            _ => {
                self.wait(1);
                self.push(bus, self.pc);
                self.pc = u16::from(y) * 8;
                self.wz = self.pc;
            }
        }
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

    fn misc(&mut self, bus: &mut impl Bus, index: Index, y: u8) {
        match y {
            0 => {
                self.pc = self.word(bus);
                self.wz = self.pc;
            }
            2 | 3 => self.immediate_port(bus, y == 3),
            4 => {
                self.wz = self.pop(bus);
                self.wait(1);
                self.push(bus, self.index(index));
                self.wait(2);
                *self.pair_mut(2, index) = self.wz;
            }
            5 => swap(&mut self.de, &mut self.hl),
            6 | 7 => {
                self.iff1 = y == 7;
                self.iff2 = self.iff1;
                self.after_ei = self.iff1;
            }
            _ => unreachable!("CB handled in prefix decoder"),
        }
    }
}
