//! Integer, packed decimal and shift units, including GX's undocumented flags.
use super::*;
use retroflux_cpu::Word as CpuWord;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Arithmetic {
    Add,
    Sub,
    Compare,
    AddX,
    SubX,
}

impl Arithmetic {
    fn uses_extend(self) -> bool {
        matches!(self, Self::AddX | Self::SubX)
    }

    #[inline(always)]
    pub(super) fn calculate<W>(self, dst: W, src: W, x: W::Flag) -> (W, W::Flag, W::Flag)
    where
        W: CpuWord + Clone,
        W::Bits: From<u8>,
    {
        let x = if self.uses_extend() { x } else { false.into() };
        if matches!(self, Self::Add | Self::AddX) {
            let sum = dst.add_flags(src, x, 0.into());
            (sum.value, sum.carry, sum.overflow)
        } else {
            // X in and C out both mean borrow, not no-borrow.
            let diff = dst.sub_flags(src, x, 0.into());
            (diff.value, diff.borrow, diff.overflow)
        }
    }
}

impl<const SUB: bool> Cpu<SUB> {
    #[inline(always)]
    pub(super) fn logic(&mut self, size: Size, value: u32) -> u32 {
        let value = value & size.mask();
        self.sr &= !(C | V | N | Z);
        self.flag(N, value & size.sign() != 0);
        self.flag(Z, value == 0);
        value
    }

    #[inline(always)]
    pub(super) fn arithmetic(&mut self, op: Arithmetic, size: Size, dst: u32, src: u32) -> u32 {
        // Signed overflow and carry are both relative to the operand width.
        match size {
            Byte => self.arithmetic_at_width(op, dst as u8, src as u8),
            Word => self.arithmetic_at_width(op, dst as u16, src as u16),
            Long => self.arithmetic_at_width(op, dst, src),
        }
    }

    #[inline(always)]
    fn arithmetic_at_width<W>(&mut self, op: Arithmetic, dst: W, src: W) -> u32
    where
        W: CpuWord<Bits = W, Flag = bool> + Copy + From<u8> + Into<u32>,
    {
        let (result, carry, overflow) = op.calculate(dst, src, self.sr & X != 0);
        self.flag(N, result.high_bit());
        self.flag(
            Z,
            result.is_zero() && (!op.uses_extend() || self.sr & Z != 0),
        );
        self.flag(V, overflow);
        self.flag(if op == Arithmetic::Compare { C } else { X | C }, carry);
        result.into()
    }

    pub(super) fn decimal(&mut self, add: bool, dst: u32, src: u32) -> u32 {
        let x = self.sr & X != 0;
        // GX derives V from a sign transition during decimal adjustment.
        let (result, carry, overflow) = if add {
            // Decimal carry starts at ten, before a binary nibble carry.
            let raw = dst + src + u32::from(x);
            let adjust = (dst & 15) + (src & 15) + u32::from(x) > 9;
            let sum = raw + if adjust { 6 } else { 0 };
            let carry = sum > 0x9f;
            let result = if carry { sum - 0xa0 } else { sum } as u8;
            (result, carry, !(raw as u8) & result)
        } else {
            let diff = (dst as u8).sub_flags(src as u8, x, 0x0f);
            let raw = diff.value;
            let correction = if diff.low_borrow { 6 } else { 0 };
            // For invalid digits the correction alone can set C, but only
            // a binary byte borrow adjusts the tens digit.
            let result = raw
                .wrapping_add(if diff.borrow { 0xa0 } else { 0 })
                .wrapping_sub(correction);
            (result, diff.borrow || raw < correction, raw & !result)
        };
        self.flag(X | C, carry);
        self.flag(N, result.high_bit());
        self.flag(V, overflow.high_bit());
        if result != 0 {
            self.sr &= !Z;
        }
        result.into()
    }

    pub(super) fn multiply(&mut self, reg: usize, src: u32, signed: bool) {
        let dst = self.r[reg] & 0xffff;
        let (result, bits) = if signed {
            (
                Word.extend(src).wrapping_mul(Word.extend(dst)),
                (src ^ (src << 1)) & 0xffff,
            )
        } else {
            (src * dst, src)
        };
        self.ticks += u64::from(38 + 2 * bits.count_ones()) * Self::CLOCK;
        self.r[reg] = self.logic(Long, result);
    }

    pub(super) fn divide(&mut self, reg: usize, src: u32, signed: bool) -> Exec {
        self.sr &= !C;
        if src == 0 {
            return Err(Fault::DivideByZero);
        }
        let dst = self.r[reg];
        let (quotient, remainder, overflow) = if signed {
            let dividend = dst as i32;
            let divisor = src as i16 as i32;
            self.variable_cycles(divs_cycles(dividend, divisor));
            if dividend == i32::MIN && divisor == -1 {
                self.r[reg] = self.logic(Word, 0);
                return Ok(());
            }
            let q = dividend / divisor;
            (q as u32, (dividend % divisor) as u32, q != q as i16 as i32)
        } else {
            let q = dst / src;
            if q > 0xffff {
                self.ticks += 10 * Self::CLOCK;
            } else {
                self.variable_cycles(divu_cycles(dst, src));
            }
            (q, dst % src, q > 0xffff)
        };
        if overflow {
            self.sr |= N | V;
        } else {
            self.r[reg] = (remainder << 16) | self.logic(Word, quotient);
        }
        Ok(())
    }

    #[retroflux_cpu::decoder(16)]
    pub(super) fn shift(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        match op {
            Memory("1110 0 kind:b2 left:bool 11 ......") => {
                let ea = self.ea(bus, op, Word);
                self.shift_value(bus, ea, kind, left, 1)
            }
            Short("1110 x:r3 left:bool 0 word:bool dynamic:bool kind:b2 y:r3") => {
                let count = self.shift_count(x, dynamic);
                self.shift_value(
                    bus,
                    Ea::Reg(y, if word { Word } else { Byte }),
                    kind,
                    left,
                    count,
                )
            }
            LongRegister("1110 x:r3 left:bool 10 dynamic:bool kind:b2 y:r3") => {
                let count = self.shift_count(x, dynamic);
                self.shift_value(bus, Ea::Reg(y, Long), kind, left, count)
            }
            _ => Err(Fault::Illegal),
        }
    }

    fn shift_count(&mut self, reg: usize, dynamic: bool) -> u32 {
        if dynamic {
            let count = self.r[reg] & 63;
            self.variable_cycles(count * 2);
            count
        } else {
            let count = if reg == 0 { 8 } else { reg as u32 };
            self.ticks += u64::from(count * 2) * Self::CLOCK;
            count
        }
    }

    fn shift_value(
        &mut self,
        bus: &mut impl Bus,
        ea: Ea,
        kind: u8,
        left: bool,
        count: u32,
    ) -> Exec {
        let size = ea.size();
        let src = self.load(bus, ea)?;
        let width = 8 * size as u32;
        let x = self.sr & X != 0;
        // Register counts are 0..=63. Widen before shifting so the count
        // never wraps at the operand width and the outgoing bit survives.
        let (result, carry, overflow) = if count == 0 {
            (src, kind == 2 && x, false)
        } else if kind == 2 {
            // ROX rotates a 9-, 17- or 33-bit ring including X.
            let bits = u64::from(src) | (u64::from(x) << width);
            let ring = width + 1;
            let rotated = rotate(bits, ring, left, count % ring);
            (rotated as u32, rotated >> width & 1 != 0, false)
        } else if kind == 3 {
            let rotated = rotate(src.into(), width, left, count & (width - 1)) as u32;
            let carry_bit = if left { 1 } else { size.sign() };
            (rotated, rotated & carry_bit != 0, false)
        } else if left {
            let shifted = u64::from(src) << count;
            // ASL sets V if the sign changed at *any* intermediate step.
            let changes = (src ^ (src << 1)) & size.mask();
            let overflow = kind == 0 && u64::from(changes) >> width.saturating_sub(count) != 0;
            (shifted as u32, shifted >> width & 1 != 0, overflow)
        } else {
            let bits = if kind == 0 {
                i64::from(size.extend(src) as i32)
            } else {
                i64::from(src)
            };
            ((bits >> count) as u32, bits >> (count - 1) & 1 != 0, false)
        };
        let value = self.logic(size, result);
        self.flag(C, carry);
        self.flag(V, overflow);
        if kind != 3 && count != 0 {
            self.flag(X, carry);
        }
        self.store(bus, ea, value)
    }
}

// Only the low `width` bits are significant; shift_value masks on writeback.
fn rotate(bits: u64, width: u32, left: bool, turns: u32) -> u64 {
    let shift = if left { turns } else { width - turns };
    (bits << shift) | (bits >> (width - shift))
}

// Timing of the restoring divide loop (GX UseDivuCycles/UseDivsCycles).
fn divu_cycles(mut dst: u32, src: u32) -> u32 {
    let mut cycles = 76;
    let divisor = src << 16;
    for _ in 0..15 {
        let carry = dst >> 31 != 0;
        dst <<= 1;
        if carry {
            dst = dst.wrapping_sub(divisor);
        } else if dst >= divisor {
            dst -= divisor;
            cycles += 2;
        } else {
            cycles += 4;
        }
    }
    cycles
}

fn divs_cycles(dst: i32, src: i32) -> u32 {
    let mut cycles = if dst < 0 { 14 } else { 12 };
    let quotient = dst.unsigned_abs() / src.unsigned_abs();
    if quotient >= 65536 {
        return cycles + 4;
    }
    cycles += 110;
    if src >= 0 {
        if dst >= 0 {
            cycles -= 2;
        } else {
            cycles += 2;
        }
    }
    cycles + 2 * (15 - (quotient >> 1).count_ones())
}
