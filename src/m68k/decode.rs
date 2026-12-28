//! `timing::cycles` rejects illegal size/mode combinations before dispatch.
//! Keep the opcode intact for EA helpers: only they consume EA extensions.
use super::{alu::Arithmetic::*, *};
use retroflux_cpu::decoder;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binary {
    Or,
    And,
    Xor,
    Arithmetic(alu::Arithmetic),
    Decimal { add: bool },
}
use Binary::*;

impl<const SUB: bool> Cpu<SUB> {
    // Keep the large opcode map out of step's interrupt and refresh path.
    // Inlining it slowed both the ADDQ loop and the mixed EA benchmark on ARM64.
    #[inline(never)]
    pub(super) fn execute(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        // The compiler makes a chain of tests of the patterns below, which are
        // hard to predict. Naming each line gets one jump and drops the rest.
        let rest = op & 0xfff;
        match op >> 12 {
            0 => self.opcode(bus, rest),
            1 => self.opcode(bus, 0x1000 | rest),
            2 => self.opcode(bus, 0x2000 | rest),
            3 => self.opcode(bus, 0x3000 | rest),
            4 => self.opcode(bus, 0x4000 | rest),
            5 => self.opcode(bus, 0x5000 | rest),
            6 => self.opcode(bus, 0x6000 | rest),
            7 => self.opcode(bus, 0x7000 | rest),
            8 => self.opcode(bus, 0x8000 | rest),
            9 => self.opcode(bus, 0x9000 | rest),
            10 => self.opcode(bus, 0xa000 | rest),
            11 => self.opcode(bus, 0xb000 | rest),
            12 => self.opcode(bus, 0xc000 | rest),
            13 => self.opcode(bus, 0xd000 | rest),
            14 => self.opcode(bus, 0xe000 | rest),
            _ => self.opcode(bus, 0xf000 | rest),
        }
    }

    #[inline(always)]
    #[decoder(16)]
    fn opcode(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        match op {
            ImmediateAndBit("0000 ............") => self.group_zero(bus, op),
            MoveByte("0001 dst:r3 mode:b3 ......") => self.move_data(bus, op, Byte, mode, dst),
            MoveLong("0010 dst:r3 mode:b3 ......") => self.move_data(bus, op, Long, mode, dst),
            MoveWord("0011 dst:r3 mode:b3 ......") => self.move_data(bus, op, Word, mode, dst),
            Control("0100 ............") => self.misc(bus, op),
            QuickShort("0101 n:u3 sub:bool 0 word:bool ......") => {
                self.quick(bus, op, if word { Word } else { Byte }, n, sub)
            }
            QuickLong("0101 n:u3 sub:bool 10 ......") => self.quick(bus, op, Long, n, sub),
            SccOrDbcc("0101 cc:b4 11 mode:b3 reg:r3") => {
                let yes = self.condition(cc);
                if mode == 1 {
                    self.dbcc(bus, reg, yes);
                    return Ok(());
                }
                // ST and SF already have their full cost in the base table.
                if mode == 0 && cc > 1 && yes {
                    self.ticks += 2 * Self::CLOCK;
                }
                let ea = self.ea(bus, op, Byte);
                self.store(bus, ea, if yes { 255 } else { 0 })
            }
            Branch("0110 cc:b4 disp:s8") => self.branch(bus, cc, disp),
            MoveQuick("0111 dst:r3 0 value:s8") => {
                self.r[dst] = self.logic(Long, value);
                Ok(())
            }
            ReservedMoveQuick("0111 ... 1 ........") => Err(Fault::Illegal),
            OrDivSbcd("1000 x:r3 high:bool width:b2 mode:b3 ...") => {
                if width == 3 {
                    let src = self.source(bus, op, Word)?;
                    self.divide(x, src, high)
                } else if high && mode < 2 {
                    self.pair(bus, op, x, Byte, Decimal { add: false })
                } else {
                    self.binary(bus, op, x, Size::decode(width), high, Or)
                }
            }
            AddSub("1 add:bool 01 x:r3 high:bool width:b2 mode:b3 ...") => {
                let kind = if add { Add } else { Sub };
                if width == 3 {
                    self.address_arithmetic(bus, op, x, high, kind)
                } else if high && mode < 2 {
                    let extend = if add { AddX } else { SubX };
                    self.pair(bus, op, x, Size::decode(width), Arithmetic(extend))
                } else {
                    self.binary(bus, op, x, Size::decode(width), high, Arithmetic(kind))
                }
            }
            LineA("1010 ............") => Err(Fault::LineA),
            CompareOrEor("1011 x:r3 high:bool width:b2 mode:b3 ...") => {
                if width == 3 {
                    self.address_arithmetic(bus, op, x, high, Compare)
                } else if high && mode == 1 {
                    self.pair(bus, op, x, Size::decode(width), Arithmetic(Compare))
                } else {
                    let kind = if high { Xor } else { Arithmetic(Compare) };
                    self.binary(bus, op, x, Size::decode(width), high, kind)
                }
            }
            AndMulAbcdExg("1100 x:r3 high:bool width:b2 y:r6") => {
                if width == 3 {
                    let src = self.source(bus, op, Word)?;
                    self.multiply(x, src, high);
                    Ok(())
                } else if high && y < 16 {
                    match width {
                        0 => return self.pair(bus, op, x, Byte, Decimal { add: true }),
                        1 => self.r.swap(x + (y & 8), y), // Dn,Dm or An,Am
                        _ => self.r.swap(x, y),           // Dn,Am
                    }
                    Ok(())
                } else {
                    self.binary(bus, op, x, Size::decode(width), high, And)
                }
            }
            ShiftRotate("1110 ............") => self.shift(bus, op),
            LineF("1111 ............") => Err(Fault::LineF),
        }
    }

    #[decoder(16)]
    fn group_zero(&mut self, bus: &mut impl Bus, op: u16) -> Exec {
        match op {
            Ori("0000 0000 width:b2 ......") => self.immediate_op(bus, op, width, Or),
            Andi("0000 0010 width:b2 ......") => self.immediate_op(bus, op, width, And),
            Subi("0000 0100 width:b2 ......") => self.immediate_op(bus, op, width, Arithmetic(Sub)),
            Addi("0000 0110 width:b2 ......") => self.immediate_op(bus, op, width, Arithmetic(Add)),
            StaticBit("0000 1000 kind:b2 ......") => {
                let index = u32::from(self.fetch(bus));
                self.bit(bus, op, index, kind)
            }
            Eori("0000 1010 width:b2 ......") => self.immediate_op(bus, op, width, Xor),
            Cmpi("0000 1100 width:b2 ......") => {
                self.immediate_op(bus, op, width, Arithmetic(Compare))
            }
            DynamicBitOrMovep("0000 x:r3 1 kind:b2 mode:b3 y:r3") => {
                if mode == 1 {
                    let size = if kind & 1 == 0 { Word } else { Long };
                    self.movep(bus, self.r[8 + y], x, size, kind >= 2)
                } else {
                    self.bit(bus, op, self.r[x], kind)
                }
            }
            _ => Err(Fault::Illegal),
        }
    }

    fn immediate_op(&mut self, bus: &mut impl Bus, op: u16, width: u8, kind: Binary) -> Exec {
        if op & 63 == 60 {
            let full = width == 1;
            if full {
                self.supervisor()?;
            }
            let value = self.fetch(bus);
            let sr = match kind {
                Or => self.sr | value,
                And => self.sr & value,
                Xor => self.sr ^ value,
                Arithmetic(_) | Decimal { .. } => {
                    unreachable!("arithmetic immediate to status register")
                }
            };
            if full {
                return self.load_sr(bus, sr);
            }
            self.sr = self.sr & !CCR | sr & CCR;
            return Ok(());
        }
        let size = Size::decode(width);
        let src = self.immediate(bus, size);
        let ea = self.ea(bus, op, size);
        self.apply_binary(bus, ea, src, kind)
    }

    fn movep(&mut self, bus: &mut impl Bus, base: u32, x: usize, size: Size, write: bool) -> Exec {
        let mut addr = self.displaced(bus, base);
        let mut result = 0;
        for i in (0..size as u32).rev() {
            if write {
                self.write(bus, addr, Byte, self.r[x] >> (8 * i))?;
            } else {
                result = result << 8 | self.read(bus, addr, Byte)?;
            }
            addr = addr.wrapping_add(2);
        }
        if !write {
            self.put(x, size, result);
        }
        Ok(())
    }

    fn bit(&mut self, bus: &mut impl Bus, op: u16, index: u32, kind: u8) -> Exec {
        let size = if op & 63 < 8 { Long } else { Byte };
        let mask = 1 << (index & (8 * size as u32 - 1));
        let ea = self.ea(bus, op, size);
        let dst = self.load(bus, ea)?;
        self.flag(Z, dst & mask == 0);
        let result = match kind {
            0 => return Ok(()),
            1 => dst ^ mask,
            2 => dst & !mask,
            _ => dst | mask,
        };
        if mask > 0xffff {
            self.ticks += 2 * Self::CLOCK;
        }
        self.store(bus, ea, result)
    }

    #[inline(always)]
    fn move_data(&mut self, bus: &mut impl Bus, op: u16, size: Size, mode: u8, dst: usize) -> Exec {
        let src = self.source(bus, op, size)?;
        if mode == 1 {
            self.r[8 + dst] = size.extend(src);
            return Ok(());
        }
        // MOVE encodes its destination register before the mode bits.
        let ea = self.ea(bus, u16::from(mode) << 3 | dst as u16, size);
        self.logic(size, src);
        match ea {
            Ea::Mem(addr, Long) if mode == 4 => self.write_reverse(bus, addr, src),
            _ => self.store(bus, ea, src),
        }
    }

    #[inline(always)]
    fn quick(&mut self, bus: &mut impl Bus, op: u16, size: Size, n: u32, sub: bool) -> Exec {
        if !sub && (op >> 3) & 7 == 0 {
            bus.counted();
        }
        let src = if n == 0 { 8 } else { n };
        if op & 56 == 8 {
            let dst = &mut self.r[8 + (op & 7) as usize];
            *dst = if sub {
                dst.wrapping_sub(src)
            } else {
                dst.wrapping_add(src)
            };
            return Ok(());
        }
        let ea = self.ea(bus, op, size);
        self.apply_binary(bus, ea, src, Arithmetic(if sub { Sub } else { Add }))
    }

    fn dbcc(&mut self, bus: &mut impl Bus, reg: usize, condition: bool) {
        if !condition {
            let count = (self.r[reg] as u16).wrapping_sub(1);
            self.put(reg, Word, count.into());
            if count != 0xffff {
                self.pc = self.displaced(bus, self.pc);
                self.ticks = self.ticks.wrapping_sub(2 * Self::CLOCK);
                bus.counted();
                return;
            }
            self.ticks += 2 * Self::CLOCK;
        }
        // Falling through skips the displacement without refilling prefetch.
        self.pc = self.pc.wrapping_add(2);
    }

    fn branch(&mut self, bus: &mut impl Bus, cc: u8, disp: u32) -> Exec {
        let word = disp == 0;
        let link = cc == 1; // BSR occupies the false condition's encoding.
        if !link && !self.condition(cc) {
            if word {
                self.pc = self.pc.wrapping_add(2);
                self.ticks += 2 * Self::CLOCK;
            } else {
                self.ticks = self.ticks.wrapping_sub(2 * Self::CLOCK);
            }
            return Ok(());
        }
        let target = if word {
            self.displaced(bus, self.pc)
        } else {
            self.pc.wrapping_add(disp)
        };
        if !link && self.pc.wrapping_sub(target) <= spin::REACH {
            self.loop_back();
        }
        self.jump(bus, target, link)
    }

    #[inline(always)]
    fn binary(
        &mut self,
        bus: &mut impl Bus,
        op: u16,
        x: usize,
        size: Size,
        reverse: bool,
        kind: Binary,
    ) -> Exec {
        let ea = self.ea(bus, op, size);
        let (src, dest) = if reverse {
            (self.r[x] & size.mask(), ea)
        } else {
            (self.load(bus, ea)?, Ea::Reg(x, size))
        };
        self.apply_binary(bus, dest, src, kind)
    }

    #[inline(always)]
    fn apply_binary(&mut self, bus: &mut impl Bus, dest: Ea, src: u32, kind: Binary) -> Exec {
        let size = dest.size();
        let dst = self.load(bus, dest)?;
        let result = match kind {
            Or => self.logic(size, dst | src),
            Xor => self.logic(size, dst ^ src),
            And => self.logic(size, dst & src),
            Arithmetic(Compare) => {
                self.arithmetic(Compare, size, dst, src);
                return Ok(());
            }
            Arithmetic(op) => self.arithmetic(op, size, dst, src),
            Decimal { add } => self.decimal(add, dst, src),
        };
        self.store(bus, dest, result)
    }

    fn address_arithmetic(
        &mut self,
        bus: &mut impl Bus,
        op: u16,
        x: usize,
        long: bool,
        kind: alu::Arithmetic,
    ) -> Exec {
        let size = if long { Long } else { Word };
        let src = size.extend(self.source(bus, op, size)?);
        let dst = self.r[x + 8];
        match kind {
            Sub => self.r[x + 8] = dst.wrapping_sub(src),
            Compare => {
                self.arithmetic(Compare, Long, dst, src);
            }
            _ => self.r[x + 8] = dst.wrapping_add(src),
        }
        Ok(())
    }

    fn pair(&mut self, bus: &mut impl Bus, op: u16, x: usize, size: Size, kind: Binary) -> Exec {
        // CMPM postincrements both operands; memory X/BCD pairs predecrement.
        let operand = |cpu: &mut Self, reg: usize| {
            if kind == Arithmetic(Compare) {
                Ea::Mem(cpu.postincrement(8 + reg, size), size)
            } else if op & 8 != 0 {
                Ea::Mem(cpu.predecrement(8 + reg, size), size)
            } else {
                Ea::Reg(reg, size)
            }
        };
        let source = operand(self, (op & 7) as usize);
        let src = self.load(bus, source)?;
        let ea = operand(self, x);
        self.apply_binary(bus, ea, src, kind)
    }
}
