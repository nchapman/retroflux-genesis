//! Base, DD and FD operands. Rust port with changes; credits and terms in ../z80.rs.

use super::*;

// Selector 6 is never a register. Its meaning depends on the family:
// indirect memory, HALT, no CB copy, or the undocumented ED port forms.
#[derive(Clone, Copy)]
pub(super) struct Reg(u8);

impl Reg {
    pub(super) fn decode(code: u8) -> Option<Self> {
        debug_assert!(code < 8);
        (code != 6).then_some(Self(code))
    }

    fn is_hl_half(self) -> bool {
        matches!(self.0, 4 | 5)
    }

    pub(super) fn read(self, cpu: &Z80, index: Index) -> u8 {
        let pair = match self.0 {
            0 | 1 => cpu.bc,
            2 | 3 => cpu.de,
            4 | 5 => cpu.index(index),
            7 => return cpu.a,
            _ => unreachable!(),
        };
        pair.to_be_bytes()[usize::from(self.0 & 1)]
    }

    pub(super) fn write(self, cpu: &mut Z80, index: Index, value: u8) {
        if self.0 == 7 {
            cpu.a = value;
        } else {
            let pair = cpu.pair_mut(self.0 >> 1, index);
            let mut bytes = pair.to_be_bytes();
            bytes[usize::from(self.0 & 1)] = value;
            *pair = u16::from_be_bytes(bytes);
        }
    }
}

// A resolved operand holds no CPU borrow. In particular, read-modify-write
// instructions fetch the displacement only once, before either data cycle.
#[derive(Clone, Copy)]
pub(super) enum ByteOperand {
    Register(Reg, Index),
    Memory(u16),
}

impl ByteOperand {
    #[inline(always)]
    pub(super) fn read(self, cpu: &mut Z80, bus: &mut impl Bus) -> u8 {
        match self {
            Self::Register(reg, index) => reg.read(cpu, index),
            Self::Memory(addr) => cpu.read(bus, addr),
        }
    }

    #[inline(always)]
    pub(super) fn write(self, cpu: &mut Z80, bus: &mut impl Bus, value: u8) {
        match self {
            Self::Register(reg, index) => reg.write(cpu, index, value),
            Self::Memory(addr) => cpu.write(bus, addr, value),
        }
    }
}

impl Z80 {
    #[inline(always)]
    pub(super) fn resolve_byte(
        &mut self,
        bus: &mut impl Bus,
        index: Index,
        code: u8,
        displacement_cycles: u64,
    ) -> ByteOperand {
        if let Some(reg) = Reg::decode(code) {
            if index != Index::Hl && reg.is_hl_half() {
                self.wait(1);
            }
            ByteOperand::Register(reg, index)
        } else {
            ByteOperand::Memory(self.operand_addr(bus, index, displacement_cycles))
        }
    }

    #[inline(always)]
    pub(super) fn move_or_halt(&mut self, bus: &mut impl Bus, index: Index, dst: u8, src: u8) {
        // H and L beside an indexed memory operand are *not* index halves.
        match (Reg::decode(dst), Reg::decode(src)) {
            (None, None) => self.halted = true,
            (None, Some(src)) => {
                let addr = self.operand_addr(bus, index, 5);
                self.write(bus, addr, src.read(self, Index::Hl));
            }
            (Some(dst), None) => {
                let addr = self.operand_addr(bus, index, 5);
                let value = self.read(bus, addr);
                dst.write(self, Index::Hl, value);
            }
            (Some(dst), Some(src)) => {
                // GX charges only one extra T-state even for LD IXH,IXL.
                if index != Index::Hl && (dst.is_hl_half() || src.is_hl_half()) {
                    self.wait(1);
                }
                let value = src.read(self, index);
                dst.write(self, index, value);
            }
        }
    }

    fn operand_addr(&mut self, bus: &mut impl Bus, index: Index, delay: u64) -> u16 {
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

    pub(super) fn condition(&self, flag: usize, set: bool) -> bool {
        (self.f & [Z, C, PV, S][flag] != 0) == set
    }

    #[inline(always)]
    pub(super) fn jump_relative(&mut self, bus: &mut impl Bus, taken: bool) {
        let offset = self.byte(bus) as i8;
        if taken {
            self.wait(5);
            self.pc = self.pc.wrapping_add_signed(i16::from(offset));
            self.wz = self.pc;
        }
    }

    // Unlike JR, even untaken JP and CALL latch the operand into WZ.
    #[inline(always)]
    pub(super) fn jump(&mut self, bus: &mut impl Bus, taken: bool) {
        self.wz = self.word(bus);
        if taken {
            self.pc = self.wz;
        }
    }

    #[inline(always)]
    pub(super) fn call(&mut self, bus: &mut impl Bus, taken: bool) {
        self.wz = self.word(bus);
        if taken {
            self.call_wz(bus);
        }
    }

    #[inline(always)]
    pub(super) fn call_wz(&mut self, bus: &mut impl Bus) {
        self.wait(1);
        self.push(bus, self.pc);
        self.pc = self.wz;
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
