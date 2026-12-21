//! Z80 arithmetic with shared carry chains. Modified Rust port of Genesis Plus
//! GX 51348f6 (Juergen Buchmueller, Eke-Eke); see ../../z80.rs for terms.

use super::*;
use crate::z80::alu::{BYTE_HALF, szp};
use retroflux_cpu::Word;

// H tracks carry/borrow out of bit 11 for pairs, not the low byte.
const PAIR_HALF: u16 = 0x0fff;

struct Arithmetic<W: Word> {
    value: W,
    half: W::Flag,
    carry: W::Flag,
    overflow: W::Flag,
    sub: bool,
}

impl<W: Word<Flag = bool>> Arithmetic<W> {
    // On subtraction C and H indicate borrows, not inverted carries.
    fn carries(&self) -> u8 {
        (u8::from(self.half) * H) | u8::from(self.carry)
    }

    fn flags(&self) -> u8 {
        self.carries() | (u8::from(self.overflow) * PV) | (u8::from(self.sub) * N)
    }
}

fn arithmetic<W: Word + Clone>(
    lhs: W,
    rhs: W,
    carry_in: W::Flag,
    sub: bool,
    mask: W::Bits,
) -> Arithmetic<W> {
    if sub {
        let diff = lhs.sub_flags(rhs, carry_in, mask);
        Arithmetic {
            value: diff.value,
            half: diff.low_borrow,
            carry: diff.borrow,
            overflow: diff.overflow,
            sub,
        }
    } else {
        let sum = lhs.add_flags(rhs, carry_in, mask);
        Arithmetic {
            value: sum.value,
            half: sum.low_carry,
            carry: sum.carry,
            overflow: sum.overflow,
            sub,
        }
    }
}

impl Z80 {
    pub(super) fn inc_dec(&mut self, value: u8, dec: bool) -> u8 {
        let out = arithmetic(value, 1, false, dec, BYTE_HALF);
        self.f = (self.f & C) | sz(out.value) | (out.flags() & !C);
        out.value
    }

    #[inline(always)]
    pub(super) fn alu(&mut self, action: u8, rhs: u8) {
        if matches!(action, 4..=6) {
            self.a = match action {
                4 => self.a & rhs,
                5 => self.a ^ rhs,
                _ => self.a | rhs,
            };
            self.f = szp(self.a) | if action == 4 { H } else { 0 };
            return;
        }
        let sub = action >= 2;
        let carry = matches!(action, 1 | 3) && self.f & C != 0;
        let out = arithmetic(self.a, rhs, carry, sub, BYTE_HALF);
        self.f = sz(out.value) | out.flags();
        if action == 7 {
            // CP gets X and Y from the operand and never writes A.
            self.f = (self.f & !XY) | (rhs & XY);
        } else {
            self.a = out.value;
        }
    }

    #[inline(always)]
    pub(super) fn sum_pair(&mut self, index: Index, pair: u8, with_carry: bool, sub: bool) {
        self.wait(7);
        let lhs = self.index(index);
        let rhs = *self.pair_mut(pair, index);
        let out = arithmetic(lhs, rhs, with_carry && self.f & C != 0, sub, PAIR_HALF);
        self.wz = lhs.wrapping_add(1);
        *self.pair_mut(2, index) = out.value;
        let high = (out.value >> 8) as u8;
        let status = if with_carry {
            (high & S) | (u8::from(out.value.is_zero()) * Z) | out.flags()
        } else {
            (self.f & (S | Z | PV)) | out.carries()
        };
        self.f = status | (high & XY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_cpu::record::Expr;

    // Independent range checks: test signed, unsigned and low-part math
    // in a type wide enough to represent the exact answer in each case.
    fn wide(lhs: i32, rhs: i32, carry: bool, sub: bool) -> i32 {
        let amount = rhs + i32::from(carry);
        if sub { lhs - amount } else { lhs + amount }
    }

    #[test]
    fn every_accumulator_operation_on_all_byte_pairs_and_carries() {
        for action in 0..8 {
            for (a, rhs, f) in retroflux_cpu::byte_cases([0, 0xff]) {
                let mut cpu = Z80 {
                    a,
                    f,
                    ..Z80::default()
                };
                cpu.alu(action, rhs);
                let sub = matches!(action, 2 | 3 | 7);
                let carry = matches!(action, 1 | 3) && f != 0;
                let calc = |x, y| wide(x, y, carry, sub);
                let unsigned = calc(i32::from(a), i32::from(rhs));
                let result = match action {
                    4 => a & rhs,
                    5 => a ^ rhs,
                    6 => a | rhs,
                    _ => unsigned as u8,
                };
                let mut flags = result & S;
                if result == 0 {
                    flags |= Z;
                }
                flags |= (if action == 7 { rhs } else { result }) & XY;
                if matches!(action, 4..=6) {
                    if action == 4 {
                        flags |= H;
                    }
                    if result.count_ones().is_multiple_of(2) {
                        flags |= PV;
                    }
                } else {
                    let signed = calc(i32::from(a as i8), i32::from(rhs as i8));
                    let low = calc(i32::from(a & 15), i32::from(rhs & 15));
                    if sub {
                        flags |= N;
                    }
                    if !(0..16).contains(&low) {
                        flags |= H;
                    }
                    if i8::try_from(signed).is_err() {
                        flags |= PV;
                    }
                    if u8::try_from(unsigned).is_err() {
                        flags |= C;
                    }
                }
                let expected = if action == 7 { a } else { result };
                assert_eq!(
                    (cpu.a, cpu.f),
                    (expected, flags),
                    "action {action} A={a} rhs={rhs} F={f}"
                );
            }
        }
    }

    #[test]
    fn inc_dec_preserve_carry_but_replace_half_and_overflow() {
        for value in 0..=u8::MAX {
            for (dec, half_at, overflow_at) in [(false, 15, 0x7f), (true, 0, 0x80)] {
                let result = value.wrapping_add_signed(if dec { -1 } else { 1 });
                let mut flags = result & (S | XY);
                if result == 0 {
                    flags |= Z;
                }
                if dec {
                    flags |= N;
                }
                if value & 15 == half_at {
                    flags |= H;
                }
                if value == overflow_at {
                    flags |= PV;
                }
                for f in [0, 0xff] {
                    let mut cpu = Z80 {
                        f,
                        ..Z80::default()
                    };
                    assert_eq!(cpu.inc_dec(value, dec), result);
                    assert_eq!(cpu.f, flags | (f & C), "value={value} dec={dec} f={f}");
                }
            }
        }
    }

    #[test]
    fn recorded_pair_arithmetic_tracks_live_carry_and_both_overflow_boundaries() {
        let values = [
            0u16, 1, 0xff, 0x0fff, 0x1000, 0x7fff, 0x8000, 0xfffe, 0xffff,
        ];
        for (op, sub) in [("ADC", false), ("SBC", true)] {
            let expr = arithmetic(
                Expr::Input(0),
                Expr::Input(1),
                // Input 2 is the whole F register; carry is bit zero.
                Expr::<u16, _>::Input(2).rotate_left(15).high_bit(),
                sub,
                PAIR_HALF,
            );
            for (lhs, rhs, f) in retroflux_cpu::operand_cases(values, [0, 1, 0xfe, 0xff]) {
                let read = |id: usize| [lhs, rhs, u16::from(f)][id];
                let calc = |x, y| wide(x, y, f & 1 != 0, sub);
                let unsigned = calc(i32::from(lhs), i32::from(rhs));
                let signed = calc(i32::from(lhs as i16), i32::from(rhs as i16));
                let low = calc(i32::from(lhs & 0xfff), i32::from(rhs & 0xfff));
                let expected = (
                    unsigned as u16,
                    !(0..4096).contains(&low),
                    u16::try_from(unsigned).is_err(),
                    i16::try_from(signed).is_err(),
                );
                let recorded = (
                    expr.value.eval(read),
                    expr.half.eval(read),
                    expr.carry.eval(read),
                    expr.overflow.eval(read),
                );
                let mut cpu = Z80 {
                    hl: lhs,
                    sp: rhs,
                    f,
                    ..Z80::default()
                };
                cpu.sum_pair(Index::Hl, 3, true, sub);
                let direct = (cpu.hl, cpu.f & H != 0, cpu.f & C != 0, cpu.f & PV != 0);
                for (path, actual) in [("recorded", recorded), ("direct", direct)] {
                    assert_eq!(
                        actual, expected,
                        "{path} {op} HL,SP: HL={lhs:04x} SP={rhs:04x} F={f:02x} (result,H,C,PV)"
                    );
                }
            }
        }
    }
}
