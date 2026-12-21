//! Checked Z80 instruction families. Modified Rust port of Genesis Plus GX
//! 51348f6 core/z80/z80.c (Juergen Buchmueller, Eke-Eke); credits, non-commercial
//! terms and notices in ../z80.rs. The machine owns all prefix fetches and timing.

use super::alu::sz;
use super::*;
use std::mem::swap;

mod arithmetic;
#[cfg(test)]
mod tests;

impl Z80 {
    // Inline the base helpers so the optimizer sees constant register and
    // operation selectors. Keep the less frequent CB and ED maps compact.
    #[inline(always)]
    #[retroflux_cpu::decoder(8, specialize, identify = base_row)]
    pub(super) fn toolkit_base(&mut self, bus: &mut impl Bus, op: u8, index: Index) {
        match op {
            Nop("00000000") => {}
            ExchangeAf("00001000") => {
                let old = self.af();
                [self.a, self.f] = self.shadow[0].to_be_bytes();
                self.shadow[0] = old;
            }
            Djnz("00010000") => {
                self.wait(1);
                self.bc = self.bc.wrapping_sub(0x100);
                self.jump_relative(bus, self.bc >> 8 != 0);
            }
            Jr("00011000") => self.jump_relative(bus, true),
            JrIf("001 cc:b2 000") => self.jump_relative(bus, self.condition(cc)),
            LoadPair("00 pair:b2 0001") => *self.pair_mut(pair, index) = self.word(bus),
            AddPair("00 pair:b2 1001") => self.sum_pair(index, pair, false, false),
            IndirectA("000 de:bool load:bool 010") => {
                self.transfer_a(bus, if de { self.de } else { self.bc }, load);
            }
            AbsolutePair("0010 load:bool 010") => self.transfer_word(bus, 2, index, load),
            AbsoluteA("0011 load:bool 010") => {
                let addr = self.word(bus);
                self.transfer_a(bus, addr, load);
            }
            IncDecPair("00 pair:b2 dec:bool 011") => {
                self.wait(2);
                let target = self.pair_mut(pair, index);
                *target = target.wrapping_add_signed(if dec { -1 } else { 1 });
            }
            IncDec("00 dst:b3 10 dec:bool") => self.modify_byte(bus, index, dst, dec),
            LoadByte("00 dst:b3 110") => self.load_byte(bus, index, dst),
            Accumulator("00 action:b3 111") => self.accumulator(action),

            Move("01 dst:b3 src:b3") => self.move_or_halt(bus, index, dst, src),
            Register("10 action:b3 src:b3") => {
                let rhs = self.alu_source(bus, index, src);
                self.toolkit_alu(action, rhs);
            }
            Immediate("11 action:b3 110") => {
                let rhs = self.byte(bus);
                self.toolkit_alu(action, rhs);
            }

            RetIf("11 cc:b3 000") => {
                self.wait(1);
                if self.condition(cc) {
                    self.ret(bus);
                }
            }
            Return("11001001") => self.ret(bus),
            Stack("11 pair:b2 0 push:bool 01") => self.stack_pair(bus, index, pair, push),
            Exx("11011001") => {
                swap(&mut self.bc, &mut self.shadow[1]);
                swap(&mut self.de, &mut self.shadow[2]);
                swap(&mut self.hl, &mut self.shadow[3]);
            }
            JumpIndex("11101001") => self.pc = self.index(index),
            LoadSp("11111001") => {
                self.wait(2);
                self.sp = self.index(index);
            }
            JumpIf("11 cc:b3 010") => self.branch(bus, self.condition(cc), false),
            Jump("11000011") => self.branch(bus, true, false),
            CallIf("11 cc:b3 100") => self.branch(bus, self.condition(cc), true),
            Call("11001101") => self.branch(bus, true, true),
            Port("1101 input:bool 011") => self.immediate_port(bus, input),
            ExchangeSp("11100011") => {
                self.wz = self.pop(bus);
                self.wait(1);
                self.push(bus, self.index(index));
                self.wait(2);
                *self.pair_mut(2, index) = self.wz;
            }
            ExchangeDeHl("11101011") => swap(&mut self.de, &mut self.hl),
            Interrupts("1111 enable:bool 011") => {
                self.iff1 = enable;
                self.iff2 = enable;
                self.after_ei = enable;
            }
            Restart("11 vector:u3 111") => {
                self.wait(1);
                self.push(bus, self.pc);
                self.pc = (vector << 3) as u16;
                self.wz = self.pc;
            }
            _ => unreachable!("prefix consumed before base dispatch"),
        }
    }

    #[inline(always)]
    fn alu_source(&mut self, bus: &mut impl Bus, index: Index, src: u8) -> u8 {
        if src == 6 {
            let addr = self.operand_addr(bus, index, 5);
            self.read(bus, addr)
        } else {
            self.index_half_delay(index, src, src);
            self.reg(src, index)
        }
    }

    #[inline(always)]
    fn jump_relative(&mut self, bus: &mut impl Bus, taken: bool) {
        let offset = self.byte(bus) as i8;
        if taken {
            self.wait(5);
            self.pc = self.pc.wrapping_add_signed(i16::from(offset));
            self.wz = self.pc;
        }
    }

    #[inline(always)]
    fn branch(&mut self, bus: &mut impl Bus, taken: bool, call: bool) {
        self.wz = self.word(bus);
        if taken {
            if call {
                self.wait(1);
                self.push(bus, self.pc);
            }
            self.pc = self.wz;
        }
    }

    #[inline(always)]
    fn stack_pair(&mut self, bus: &mut impl Bus, index: Index, pair: u8, push: bool) {
        if push {
            self.wait(1);
            let value = if pair == 3 {
                self.af()
            } else {
                *self.pair_mut(pair, index)
            };
            self.push(bus, value);
        } else {
            let value = self.pop(bus);
            if pair == 3 {
                [self.a, self.f] = value.to_be_bytes();
            } else {
                *self.pair_mut(pair, index) = value;
            }
        }
    }

    #[inline(always)]
    fn modify_byte(&mut self, bus: &mut impl Bus, index: Index, dst: u8, dec: bool) {
        if dst == 6 {
            let addr = self.operand_addr(bus, index, 5);
            let old = self.read(bus, addr);
            self.wait(1);
            let result = self.inc_dec(old, dec);
            self.write(bus, addr, result);
        } else {
            self.index_half_delay(index, dst, dst);
            let result = self.inc_dec(self.reg(dst, index), dec);
            self.set_reg(dst, index, result);
        }
    }

    #[inline(always)]
    fn load_byte(&mut self, bus: &mut impl Bus, index: Index, dst: u8) {
        if dst == 6 {
            let addr = self.operand_addr(bus, index, 2);
            let value = self.byte(bus);
            self.write(bus, addr, value);
        } else {
            self.index_half_delay(index, dst, dst);
            let value = self.byte(bus);
            self.set_reg(dst, index, value);
        }
    }

    #[inline(always)]
    fn move_or_halt(&mut self, bus: &mut impl Bus, index: Index, dst: u8, src: u8) {
        // H and L beside an indexed memory operand are *not* index halves.
        match (dst, src) {
            (6, 6) => self.halted = true,
            (6, _) => {
                let addr = self.operand_addr(bus, index, 5);
                self.write(bus, addr, self.reg(src, Index::Hl));
            }
            (_, 6) => {
                let addr = self.operand_addr(bus, index, 5);
                let value = self.read(bus, addr);
                self.set_reg(dst, Index::Hl, value);
            }
            _ => {
                self.index_half_delay(index, dst, src);
                self.set_reg(dst, index, self.reg(src, index));
            }
        }
    }

    #[retroflux_cpu::decoder(8, identify = ed_row)]
    pub(super) fn toolkit_ed(&mut self, bus: &mut impl Bus, op: u8) {
        match op {
            Port("01 reg:b3 00 output:bool") => self.register_port(bus, reg, output),
            Arithmetic("01 pair:b2 add:bool 010") => self.sum_pair(Index::Hl, pair, true, !add),
            Transfer("01 pair:b2 load:bool 011") => self.transfer_word(bus, pair, Index::Hl, load),
            Neg("01 ... 100") => {
                let value = std::mem::take(&mut self.a);
                self.toolkit_alu(2, value);
            }
            Retn("01 ... 101") => {
                self.ret(bus);
                self.iff1 = self.iff2;
            }
            Mode("01 . mode:r2 110") => self.im = [0, 0, 1, 2][mode],
            Special("010 load:bool refresh:bool 111") => {
                self.wait(1);
                let reg = if refresh { &mut self.r } else { &mut self.i };
                if load {
                    self.a = *reg;
                    self.f = (self.f & C) | sz(self.a) | if self.iff2 { PV } else { 0 };
                } else {
                    *reg = self.a;
                }
            }
            Digits("0110 left:bool 111") => self.rotate_digits(bus, left),
            Block("101 repeat:bool dec:bool 0 io:bool kind:bool") => {
                let delta = if dec { -1 } else { 1 };
                let more = if io {
                    self.block_io(bus, delta, kind)
                } else {
                    self.block_memory(bus, delta, kind)
                };
                self.hl = self.hl.wrapping_add_signed(delta);
                if more && repeat {
                    self.pc = self.pc.wrapping_sub(2);
                    if !io {
                        self.wz = self.pc.wrapping_add(1);
                    }
                    self.wait(5);
                }
            }
            _ => {} // Undefined ED: both fetches have already been charged.
        }
    }

    pub(super) fn toolkit_cb(&mut self, bus: &mut impl Bus, op: u8, indexed: Option<u16>) {
        let reg = op & 7;
        let addr = indexed.or_else(|| (reg == 6).then_some(self.hl));
        let value = if let Some(addr) = addr {
            self.wait(1);
            self.read(bus, addr)
        } else {
            self.reg(reg, Index::Hl)
        };
        // Indexed operations can write both memory and a plain register.
        // BIT only observes the operand, including the undocumented aliases.
        if let Some(result) = self.cb_result(op, value, addr.is_some()) {
            if let Some(addr) = addr {
                self.write(bus, addr, result);
            }
            if reg != 6 {
                self.set_reg(reg, Index::Hl, result);
            }
        }
    }

    #[retroflux_cpu::decoder(8, identify = cb_row)]
    fn cb_result(&mut self, op: u8, value: u8, memory: bool) -> Option<u8> {
        match op {
            Shift("00 action:b3 ...") => Some(self.rotate(action, value)),
            Bit("01 bit:u3 ...") => {
                let xy = if memory { (self.wz >> 8) as u8 } else { value };
                let tested = value & (1 << bit);
                self.f = (self.f & C) | H | (xy & XY) | (tested & S);
                if tested == 0 {
                    self.f |= Z | PV;
                }
                None
            }
            Reset("10 bit:u3 ...") => Some(value & !(1 << bit)),
            Set("11 bit:u3 ...") => Some(value | (1 << bit)),
            _ => unreachable!("complete CB map"),
        }
    }
}

// Only prefixes escape the base map. ED 77 and 7F are undefined.
retroflux_cpu::assert_byte_map!(Z80::base_row, except 0xcb | 0xdd | 0xed | 0xfd);
retroflux_cpu::assert_byte_map!(Z80::cb_row);
retroflux_cpu::assert_byte_map!(
    Z80::ed_row,
    only 0x40..=0x76 | 0x78..=0x7e | 0xa0..=0xa3 | 0xa8..=0xab | 0xb0..=0xb3 | 0xb8..=0xbb,
);
