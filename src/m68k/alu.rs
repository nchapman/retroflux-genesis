//! Integer, packed decimal and shift units, including GX's undocumented flags.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Arithmetic {
    Add,
    Sub,
    Compare,
    AddX,
    SubX,
}

impl M68k {
    pub(super) fn logic(&mut self, size: Size, value: u32) -> u32 {
        let value = value & size.mask();
        self.sr &= !(C | V | N | Z);
        self.flag(N, value & size.sign() != 0);
        self.flag(Z, value == 0);
        value
    }

    pub(super) fn arithmetic(&mut self, op: Arithmetic, size: Size, dst: u32, src: u32) -> u32 {
        use Arithmetic::*;
        let extend = matches!(op, AddX | SubX);
        let extra = u32::from(extend && self.sr & X != 0);
        let (result, carry, overflow) = if matches!(op, Add | AddX) {
            let sum = u64::from(dst) + u64::from(src) + u64::from(extra);
            let result = sum as u32;
            (
                result,
                sum > u64::from(size.mask()),
                (src ^ result) & (dst ^ result),
            )
        } else {
            let result = dst.wrapping_sub(src).wrapping_sub(extra);
            (
                result,
                dst < src || (dst == src && extra != 0),
                (src ^ dst) & (result ^ dst),
            )
        };
        let result = result & size.mask();
        self.flag(N, result & size.sign() != 0);
        self.flag(Z, result == 0 && (!extend || self.sr & Z != 0));
        self.flag(V, overflow & size.sign() != 0);
        self.flag(C, carry);
        if op != Compare {
            self.flag(X, carry);
        }
        result
    }

    pub(super) fn decimal(&mut self, add: bool, dst: u32, src: u32) -> u32 {
        let extra = u32::from(self.sr & X != 0);
        let (result, carry, overflow) = if add {
            let correction = if (src & 15) + (dst & 15) + extra > 9 {
                6
            } else {
                0
            };
            let raw = src + dst + extra;
            let sum = raw + correction;
            let carry = sum > 0x9f;
            let result = if carry { sum - 0xa0 } else { sum };
            (result, carry, !raw & result)
        } else {
            let correction = if (dst & 15) < (src & 15) + extra {
                6
            } else {
                0
            };
            let raw = dst.wrapping_sub(src + extra);
            let result = raw
                .wrapping_add(if raw > 255 { 0xa0 } else { 0 })
                .wrapping_sub(correction);
            (result, raw > 255 || raw < correction, raw & !result)
        };
        let result = result & 0xff;
        self.flag(X | C, carry);
        self.flag(N, result & 0x80 != 0);
        self.flag(V, overflow & 0x80 != 0);
        if result != 0 {
            self.sr &= !Z;
        }
        result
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
        self.ticks += u64::from(38 + 2 * bits.count_ones()) * CLOCK;
        self.r[reg] = self.logic(Long, result);
    }

    pub(super) fn divide(&mut self, reg: usize, src: u32, signed: bool) -> Exec {
        self.sr &= !C;
        if src == 0 {
            return Err(Fault::Exception(5));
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
                self.ticks += 10 * CLOCK;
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
                self.shift_value(bus, ea, Word, kind, left, 1)
            }
            Short("1110 x:r3 left:bool 0 word:bool dynamic:bool kind:b2 y:r3") => {
                let count = self.shift_count(x, dynamic);
                self.shift_value(
                    bus,
                    Ea::Reg(y),
                    if word { Word } else { Byte },
                    kind,
                    left,
                    count,
                )
            }
            LongRegister("1110 x:r3 left:bool 10 dynamic:bool kind:b2 y:r3") => {
                let count = self.shift_count(x, dynamic);
                self.shift_value(bus, Ea::Reg(y), Long, kind, left, count)
            }
            _ => Err(Fault::Exception(4)),
        }
    }

    fn shift_count(&mut self, reg: usize, dynamic: bool) -> u32 {
        if dynamic {
            let count = self.r[reg] & 63;
            self.variable_cycles(count * 2);
            count
        } else {
            let count = if reg == 0 { 8 } else { reg as u32 };
            self.ticks += u64::from(count * 2) * CLOCK;
            count
        }
    }

    fn shift_value(
        &mut self,
        bus: &mut impl Bus,
        ea: Ea,
        size: Size,
        kind: u8,
        left: bool,
        count: u32,
    ) -> Exec {
        let mut value = self.load(bus, ea, size)?;
        let mut carry = kind == 2 && self.sr & X != 0;
        let mut overflow = false;
        // The serial path also handles counts >= width, including ROX's extra bit.
        for _ in 0..count {
            let sign = value & size.sign() != 0;
            let out = if left { sign } else { value & 1 != 0 };
            let incoming = match kind {
                0 => !left && sign,
                1 => false,
                2 => carry,
                _ => out,
            };
            if left {
                value = ((value << 1) & size.mask()) | u32::from(incoming);
                overflow |= kind == 0 && sign != (value & size.sign() != 0);
            } else {
                value = (value >> 1) | if incoming { size.sign() } else { 0 };
            }
            carry = out;
        }
        self.logic(size, value);
        self.flag(C, carry);
        self.flag(V, overflow);
        if kind != 3 && count != 0 {
            self.flag(X, carry);
        }
        self.store(bus, ea, size, value)
    }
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
