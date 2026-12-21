//! Z80 arithmetic with shared carry chains. Modified Rust port of Genesis Plus
//! GX 51348f6 (Juergen Buchmueller, Eke-Eke); see ../../z80.rs for terms.

use super::*;
use crate::z80::alu::szp;
use retroflux_cpu::Word;

struct Arithmetic<W: Word> {
    value: W,
    half: W::Flag,
    carry: W::Flag,
    overflow: W::Flag,
}

// Half carry crosses bit 3 in A and bit 11 in HL. Signed overflow is a
// change of sign relative to both operands for addition, or to the left
// operand when the operands had opposite signs for subtraction.
fn arithmetic<W: Word + Clone>(
    lhs: W,
    rhs: W,
    carry: W::Flag,
    sub: bool,
    mask: W::Bits,
) -> Arithmetic<W> {
    let (value, half, carry) = if sub {
        lhs.clone().sub_with_borrow(rhs.clone(), carry, mask)
    } else {
        lhs.clone().add_with_carry(rhs.clone(), carry, mask)
    };
    let signs = if sub {
        lhs.clone() ^ rhs
    } else {
        value.clone() ^ rhs
    };
    let overflow = ((lhs ^ value.clone()) & signs).high_bit();
    Arithmetic {
        value,
        half,
        carry,
        overflow,
    }
}

impl Z80 {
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
        let out = arithmetic(self.a, rhs, carry, sub, 0x0f);
        self.f = sz(out.value)
            | (u8::from(out.half) * H)
            | u8::from(out.carry)
            | (u8::from(out.overflow) * PV)
            | (u8::from(sub) * N);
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
        let out = arithmetic(lhs, rhs, with_carry && self.f & C != 0, sub, 0x0fff);
        self.wz = lhs.wrapping_add(1);
        *self.pair_mut(2, index) = out.value;
        let high = (out.value >> 8) as u8;
        let status = if with_carry {
            (high & S)
                | (u8::from(out.value == 0) * Z)
                | (u8::from(out.overflow) * PV)
                | (u8::from(sub) * N)
        } else {
            self.f & (S | Z | PV)
        };
        self.f = status | (high & XY) | (u8::from(out.half) * H) | u8::from(out.carry);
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
    fn recorded_pair_arithmetic_tracks_live_carry_and_both_overflow_boundaries() {
        let values = [0, 1, 0xff, 0x0fff, 0x1000, 0x7fff, 0x8000, 0xfffe, 0xffff];
        for sub in [false, true] {
            let expr = arithmetic(
                Expr::Input(0),
                Expr::Input(1),
                Expr::<u16, _>::Input(2).high_bit(),
                sub,
                0x0fff,
            );
            for lhs in values {
                for rhs in values {
                    for carry in [false, true] {
                        let read = |id: usize| [lhs, rhs, u16::from(carry) << 15][id];
                        let calc = |x, y| wide(x, y, carry, sub);
                        let unsigned = calc(i32::from(lhs), i32::from(rhs));
                        let signed = calc(i32::from(lhs as i16), i32::from(rhs as i16));
                        let low = calc(i32::from(lhs & 0xfff), i32::from(rhs & 0xfff));
                        assert_eq!(expr.value.eval(read), unsigned as u16);
                        assert_eq!(expr.half.eval(read), !(0..4096).contains(&low));
                        assert_eq!(expr.carry.eval(read), u16::try_from(unsigned).is_err());
                        assert_eq!(expr.overflow.eval(read), i16::try_from(signed).is_err());
                    }
                }
            }
        }
    }
}
