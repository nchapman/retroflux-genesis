use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Read8(u32),
    Read16(u32),
    Write8(u32, u8),
    Write16(u32, u16),
}
use Access::*;

#[derive(Clone, Default)]
struct Ram {
    bytes: Vec<u8>,
    level: u8,
    irq_on_write: Option<(u32, u8)>,
    unmasked: u8,
    events: Vec<(u64, Access)>,
    counted: u32,
}

impl Ram {
    fn words(&mut self, addr: usize, data: &[u16]) {
        for (slot, word) in self.bytes[addr..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(data)
        {
            slot.copy_from_slice(&word.to_be_bytes());
        }
    }

    fn word(&self, addr: usize) -> u16 {
        u16::from_be_bytes([self.bytes[addr], self.bytes[addr + 1]])
    }
}

impl Bus for Ram {
    fn phase(&self, ticks: u64) -> u64 {
        crate::timing::Timing::default().phase(ticks)
    }
    fn read8(&mut self, at: u64, a: u32, _pc: u32) -> u8 {
        self.events.push((at, Read8(a)));
        self.bytes[a as usize & 0xfff]
    }

    fn read16(&mut self, at: u64, a: u32, _pc: u32) -> u16 {
        self.events.push((at, Read16(a)));
        self.word(a as usize & 0xfff)
    }

    fn write8(&mut self, at: u64, a: u32, v: u8) {
        self.events.push((at, Write8(a, v)));
        self.bytes[a as usize & 0xfff] = v;
    }

    fn write16(&mut self, at: u64, a: u32, v: u16) {
        if let Some((addr, level)) = self.irq_on_write
            && a == addr
        {
            self.unmasked = level;
        }
        self.events.push((at, Write16(a, v)));
        self.words(a as usize & 0xfff, &[v]);
    }

    fn irq(&self) -> u8 {
        self.level
    }

    fn instruction(&mut self, _at: u64, _duration: u64) {
        self.unmasked = 0;
    }

    fn unmasked_irq(&self) -> u8 {
        self.unmasked
    }

    fn request(&mut self, level: u8) {
        self.level = level;
    }

    fn counted(&mut self) {
        self.counted += 1;
    }

    fn slice_end(&self) -> u64 {
        u64::MAX
    }

    fn acknowledge(&mut self, level: u8) {
        assert_eq!(level, self.level);
        self.level = 0;
    }
}

fn setup(program: &[u16]) -> (M68k, Ram) {
    let mut ram = Ram {
        bytes: vec![0; 4096],
        ..Ram::default()
    };
    ram.words(0, &[0, 0x800, 0, 0x100]);
    ram.words(0x100, program);
    let mut cpu = M68k::default();
    cpu.reset(&mut ram);
    (cpu, ram)
}

#[test]
fn counting_in_a_data_register_is_reported() {
    // ADDQ to D0, A0 and memory; SUBQ; DBF taken, then expiring.
    for (program, d1, counted) in [
        ([0x5240, 0], 0, 1),
        ([0x5248, 0], 0, 0),
        ([0x5278, 0x400], 0, 0),
        ([0x5340, 0], 0, 0),
        ([0x51c9, 0xfffe], 1, 1),
        ([0x51c9, 0xfffe], 0, 0),
    ] {
        let (mut cpu, mut bus) = setup(&program);
        cpu.r[1] = d1;
        cpu.step(&mut bus);
        assert_eq!(bus.counted, counted, "{:04x} {d1}", program[0]);
    }
}

#[test]
fn indexed_modes_use_extension_pc_and_ignore_scale_bits() {
    // LEA (-3,PC,D2.W),A0; LEA (-1,A0,A1.L),A2. Do not align LEA targets.
    let (mut cpu, mut bus) = setup(&[0x41fb, 0x27fd, 0x45f0, 0x98ff]);
    cpu.r[2] = 0x1234_fffe;
    cpu.r[9] = 0x10002;
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[8], cpu.pc), (0xfd, 0x104));
    cpu.step(&mut bus);
    assert_eq!((cpu.r[10], cpu.pc), (0x100fe, 0x108));
    assert_eq!(
        bus.events,
        [
            (40 * CLOCK, Read16(0x100)),
            (40 * CLOCK, Read16(0x102)),
            (40 * CLOCK, Read16(0x104)),
            (52 * CLOCK, Read16(0x106)),
            (52 * CLOCK, Read16(0x108)),
        ]
    );
}

#[test]
fn pc_relative_data_aligns_words_but_not_bytes() {
    for (opcode, access, value) in [
        (0x103a, Read8(0x301), 0x34),
        (0x303a, Read16(0x300), 0x1234),
    ] {
        // MOVE.B/W ($1ff,PC),D0
        let (mut cpu, mut bus) = setup(&[opcode, 0x1ff]);
        bus.words(0x300, &[0x1234]);
        bus.events.clear();
        cpu.step(&mut bus);
        assert_eq!((cpu.r[0], cpu.pc, cpu.ticks), (value, 0x104, 52 * CLOCK));
        assert_eq!(
            bus.events,
            [Read16(0x100), Read16(0x102), Read16(0x104), access].map(|event| (40 * CLOCK, event))
        );
    }
}

#[test]
fn byte_stack_updates_stride_two_but_transfer_one_byte() {
    // MOVE.B -(A7),(A0)+; NOT.B (A7)+
    let (mut cpu, mut bus) = setup(&[0x10e7, 0x461f]);
    cpu.r[8] = 0x301;
    bus.words(0x7fe, &[0x5a11]);
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[SP], cpu.r[8]), (0x7fe, 0x302));
    cpu.step(&mut bus);
    assert_eq!((cpu.r[SP], bus.word(0x7fe)), (0x800, 0xa511));
    assert_eq!(
        bus.events,
        [
            (40 * CLOCK, Read16(0x100)),
            (40 * CLOCK, Read16(0x102)),
            (40 * CLOCK, Read8(0x7fe)),
            (40 * CLOCK, Write8(0x301, 0x5a)),
            (54 * CLOCK, Read16(0x104)),
            (54 * CLOCK, Read8(0x7fe)),
            (54 * CLOCK, Write8(0x7fe, 0xa5)),
        ]
    );
}

#[test]
fn move_reads_source_before_consuming_destination_extension() {
    // MOVE.W (A0)+,(-2,A1). Odd source aborts before the extension fetch;
    // the postincrement still commits and the frame contains the original EA.
    for odd in [false, true] {
        let (mut cpu, mut bus) = setup(&[0x3358, 0xfffe]);
        cpu.r[8] = 0x300 + u32::from(odd);
        cpu.r[9] = 0x402;
        bus.words(0x300, &[0x1234]);
        bus.words(12, &[0, 0x500]);
        bus.events.clear();
        cpu.step(&mut bus);
        let at = 40 * CLOCK;
        if odd {
            assert_eq!((cpu.r[8], cpu.pc, cpu.ticks), (0x303, 0x500, 74 * CLOCK));
            assert_eq!(
                bus.events,
                [
                    Read16(0x100),
                    Read16(0x102),
                    Write16(0x7fc, 0),
                    Write16(0x7fe, 0x102),
                    Write16(0x7fa, 0x2704),
                    Write16(0x7f8, 0x3358),
                    Write16(0x7f4, 0),
                    Write16(0x7f6, 0x301),
                    Write16(0x7f2, 0x15),
                    Read16(12),
                    Read16(14),
                ]
                .map(|event| (at, event))
            );
        } else {
            assert_eq!((cpu.r[8], cpu.pc, cpu.ticks), (0x302, 0x104, 56 * CLOCK));
            assert_eq!(
                bus.events,
                [
                    Read16(0x100),
                    Read16(0x102),
                    Read16(0x300),
                    Read16(0x104),
                    Write16(0x400, 0x1234)
                ]
                .map(|event| (at, event))
            );
        }
    }
}

#[test]
fn movem_predecrement_writes_old_base_then_commits_final_address() {
    // MOVEM.L D0/A0,-(A0): reversed mask, low word first for each register.
    let (mut cpu, mut bus) = setup(&[0x48e0, 0x8080]);
    cpu.r[8] = 0x308;
    cpu.r[0] = 0x1234_5678;
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[8], cpu.ticks), (0x300, 64 * CLOCK));
    assert_eq!(
        bus.events,
        [
            Read16(0x100),
            Read16(0x102),
            Read16(0x104),
            Write16(0x306, 0x308),
            Write16(0x304, 0),
            Write16(0x302, 0x5678),
            Write16(0x300, 0x1234)
        ]
        .map(|event| (40 * CLOCK, event))
    );
}

#[test]
fn movem_pc_relative_aligns_data_but_not_trailing_read() {
    let (mut cpu, mut bus) = setup(&[0x4cba, 1, 5, 0, 0x8123]);
    bus.words(12, &[0, 0x400]);
    cpu.step(&mut bus);
    assert_eq!(cpu.r[0], 0xffff8123);
    assert_eq!((cpu.pc, cpu.r[SP]), (0x400, 0x7f2));
    assert_eq!(bus.word(0x7f6), 0x10b);
    assert_eq!(bus.word(0x7f8), 0x4cba);
}

#[test]
fn interrupt_uses_frame_local_e_clock_phase() {
    let (mut cpu, mut bus) = setup(&[0x4e71]);
    cpu.sr = 0x2000;
    cpu.ticks = 3420 * 262 + 40 * CLOCK;
    bus.level = 6;
    bus.words(30 * 4, &[0, 0x300]);
    cpu.poll(&mut bus);
    assert_eq!(cpu.ticks, 3420 * 262 + 90 * CLOCK);
}

#[test]
fn stop_unmasks_pending_irq_before_charging_instruction_and_rte_returns() {
    let (mut cpu, mut bus) = setup(&[0x4e72, 0x2000, 0x7001]);
    bus.words(30 * 4, &[0, 0x300]);
    bus.words(0x300, &[0x4e73]);
    bus.level = 6;
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.sr, bus.level), (0x300, 0x2600, 0));
    assert_eq!(cpu.ticks, (40 + 50 + 4) * CLOCK);
    assert_eq!((bus.word(0x7fa), bus.word(0x7fe)), (0x2000, 0x104));
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.sr, cpu.r[SP]), (0x104, 0x2000, 0x800));
    cpu.step(&mut bus);
    assert_eq!(cpu.r[0], 1);
}

#[test]
fn stopped_user_waits_for_unmasked_irq_then_returns_on_the_user_stack() {
    let (mut cpu, mut bus) = setup(&[0x4e72, 0x0410, 0x7007]);
    cpu.other_sp = 0x600;
    bus.words(15 * 4, &[0, 0x300]); // uninitialized autovector
    bus.words(0x300, &[0x4e73]);
    bus.level = 4;
    cpu.step(&mut bus);
    assert!(cpu.stopped);
    assert_eq!((cpu.pc, cpu.r[SP], cpu.other_sp), (0x104, 0x600, 0x800));
    bus.events.clear();
    cpu.step(&mut bus);
    assert!(bus.events.is_empty());
    assert_eq!((cpu.ticks, bus.level), (48 * CLOCK, 4));
    bus.level = 6;
    cpu.poll(&mut bus);
    assert!(!cpu.stopped);
    assert_eq!((cpu.pc, cpu.sr, cpu.ticks), (0x300, 0x2610, 100 * CLOCK));
    let at = 48 * CLOCK;
    assert_eq!(
        bus.events,
        [
            (at, Read16(120)),
            (at, Read16(122)),
            (at, Read16(60)),
            (at, Read16(62)),
            (at, Write16(0x7fc, 0)),
            (at, Write16(0x7fe, 0x104)),
            (at, Write16(0x7fa, 0x0410)),
        ]
    );
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.pc, cpu.sr, cpu.r[SP], cpu.other_sp),
        (0x104, 0x0410, 0x600, 0x800)
    );
    cpu.step(&mut bus);
    assert_eq!((cpu.r[0], cpu.ticks), (7, 124 * CLOCK));
}

#[test]
fn reset_prefetch_and_checkpoint_preserve_next_bus_access() {
    let (mut cpu, mut bus) = setup(&[0x7001, 0x5280, 0x4e71]); // MOVEQ; ADDQ.L; NOP
    assert_eq!(
        (cpu.pc, cpu.r[SP], cpu.sr, cpu.ticks),
        (0x100, 0x800, 0x2704, 40 * CLOCK)
    );
    assert_eq!(bus.events, [0, 2, 4, 6, 8].map(|addr| (0, Read16(addr))));
    cpu.step(&mut bus);
    bus.words(0x102, &[0x70ff]); // The second opcode was already prefetched.
    let mut state = [0; M68k::SIZE];
    retroflux_state::encode(&cpu, &mut state).unwrap();
    let mut restored: M68k = retroflux_state::decode(&state).unwrap();
    let mut other = bus.clone();
    cpu.step(&mut bus);
    restored.step(&mut other);
    assert_eq!((restored.r[0], restored.ticks), (2, 52 * CLOCK));
    assert_eq!(bus.events, other.events);
    assert_eq!(bus.events.last(), Some(&(44 * CLOCK, Read16(0x104))));
    *state.last_mut().unwrap() = 8;
    assert!(retroflux_state::decode::<M68k>(&state).is_err());
}

#[test]
fn move_long_predecrement_wraps_bus_and_refresh_precedes_data() {
    let (mut cpu, mut bus) = setup(&[0x2100]); // MOVE.L D0,-(A0)
    cpu.r[0] = 0x12345678;
    cpu.r[8] = 2;
    const REFRESH: u64 = M68k::REFRESH;
    cpu.ticks = REFRESH;
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!(cpu.r[8], 0xffff_fffe);
    let at = REFRESH + 2 * CLOCK;
    assert_eq!(
        bus.events,
        [
            (REFRESH, Read16(0x100)),
            (REFRESH, Read16(0x102)),
            (at, Write16(0, 0x5678)),
            (at, Write16(0xff_fffe, 0x1234))
        ]
    );
    assert_eq!(cpu.ticks, at + 12 * CLOCK);
}

#[test]
fn privilege_violation_switches_stack_and_restarts_faulting_instruction() {
    let (mut cpu, mut bus) = setup(&[0x46fc, 0x0001, 0x4e70]); // Enter user mode; RESET
    bus.words(8 * 4, &[0, 0x600]);
    cpu.other_sp = 0x566;
    cpu.step(&mut bus);
    assert_eq!(cpu.r[SP], 0x566);
    let before = cpu.ticks;
    cpu.step(&mut bus);
    assert_eq!(cpu.ticks - before, 34 * CLOCK);
    assert_eq!(
        (cpu.pc, cpu.sr, cpu.r[SP], cpu.other_sp),
        (0x600, 0x2001, 0x7fa, 0x566)
    );
    assert_eq!((bus.word(0x7fa), bus.word(0x7fe)), (1, 0x104));
}

// Use mathematical ranges, not the toolkit's bitwise overflow predicates.
fn expected_extend(mask: u32, direction: i64, dst: u32, src: u32, sr: u16) -> (u32, u16) {
    let sign = i64::from(mask / 2 + 1);
    let signed = |v: u32| (i64::from(v) ^ sign) - sign;
    let x = i64::from(sr & X != 0);
    let wide = i64::from(dst) + direction * (i64::from(src) + x);
    let sum = signed(dst) + direction * (signed(src) + x);
    let result = wide as u32 & mask;
    let mut expected = sr & !CCR;
    if !(0..=i64::from(mask)).contains(&wide) {
        expected |= X | C;
    }
    if !(-sign..sign).contains(&sum) {
        expected |= V;
    }
    if signed(result) < 0 {
        expected |= N;
    }
    if result == 0 {
        expected |= sr & Z;
    }
    (result, expected)
}

#[test]
fn byte_extend_matches_unsigned_and_signed_ranges() {
    use alu::Arithmetic::{AddX, SubX};
    let mut cpu = M68k::default();
    for (dst, src, x) in retroflux_cpu::byte_cases([false, true]) {
        let (dst, src) = (dst.into(), src.into());
        for (op, direction) in [(AddX, 1), (SubX, -1)] {
            cpu.sr = S | Z | if x { X } else { 0 };
            let expected = expected_extend(255, direction, dst, src, cpu.sr);
            let result = cpu.arithmetic(op, Byte, dst, src);
            assert_eq!((result, cpu.sr), expected, "{dst} {direction} {src} X={x}");
        }
    }
}

#[test]
fn recorded_extend_matches_word_and_long_register_instructions() {
    use alu::Arithmetic::{AddX, SubX};
    use retroflux_cpu::{Word as CpuWord, operand_cases, record::Expr};

    // ADDX/SUBX D0,D7. Bind the operands and incoming X afresh, without
    // recording register access, sticky Z or partial register writeback.
    fn check<T>(values: [T; 6], mask: u32, add: u16, sub: u16, cycles: u64)
    where
        T: CpuWord<Bits = T, Flag = bool> + Copy + From<u8> + Into<u32>,
    {
        for (opcode, op, direction) in [(add, AddX, 1), (sub, SubX, -1)] {
            let x = Expr::<T, _>::Input(2).wrapping_bit(4);
            let (value, carry, overflow) = op.calculate(Expr::Input(0), Expr::Input(1), x);
            for (dst, src, flags) in operand_cases(values, [0, X, Z, X | Z]) {
                let before = 0x2700 | flags | C | V | N;
                let inputs = [dst, src, T::from(before as u8)];
                let read = |i: usize| inputs[i];
                let (dst, src) = (dst.into(), src.into());
                let (result, sr) = expected_extend(mask, direction, dst, src, before);
                assert_eq!(
                    (
                        value.eval(read).into(),
                        carry.eval(read),
                        overflow.eval(read)
                    ),
                    (result, sr & C != 0, sr & V != 0),
                    "recorded {opcode:04x}: D7={dst:08x} D0={src:08x} flags={flags:02x}"
                );

                let (mut cpu, mut bus) = setup(&[opcode]);
                let upper = 0xa5a5_0000 & !mask;
                cpu.r[7] = upper | dst;
                cpu.r[0] = src;
                cpu.sr = before;
                bus.events.clear();
                cpu.step(&mut bus);
                assert_eq!(
                    (cpu.r[7], cpu.r[0], cpu.sr, cpu.pc, cpu.ticks),
                    (upper | result, src, sr, 0x102, (40 + cycles) * CLOCK),
                    "{opcode:04x}: D7={dst:08x} D0={src:08x} sr={before:04x} bus={:?}",
                    bus.events
                );
                assert_eq!(
                    bus.events,
                    [(40 * CLOCK, Read16(0x100)), (40 * CLOCK, Read16(0x102))],
                    "{opcode:04x}: D7={dst:08x} D0={src:08x} sr={before:04x}"
                );
            }
        }
    }
    check(
        [0u16, 1, 0x7fff, 0x8000, 0xfffe, 0xffff],
        0xffff,
        0xdf40,
        0x9f40,
        4,
    );
    check(
        [0u32, 1, 0x7fff_ffff, 0x8000_0000, 0xffff_fffe, u32::MAX],
        u32::MAX,
        0xdf80,
        0x9f80,
        8,
    );
}

#[test]
fn carry_borrow_and_compare_at_each_width() {
    use alu::Arithmetic::*;
    let mut cpu = M68k::default();
    for (size, sign, max) in [
        (Byte, 0x80, 255),
        (Word, 0x8000, 65535),
        (Long, 0x8000_0000, u32::MAX),
    ] {
        for (op, dst, src, before, value, flags) in [
            (Add, sign, sign, X, 0, X | Z | V | C),
            (AddX, 0, max, X, 0, X | C),
            (Sub, sign, 1, X, sign - 1, V),
            (SubX, max, max, X | Z, max, X | N | C),
            (Compare, 0, 1, 0, max, N | C),
            (Compare, sign, sign, X, 0, X | Z),
        ] {
            cpu.sr = S | before;
            let result = cpu.arithmetic(op, size, dst, src);
            assert_eq!((result, cpu.sr), (value, S | flags));
        }
    }
}

#[test]
fn valid_packed_decimal_matches_base_100() {
    fn packed(value: i32) -> u32 {
        ((value / 10) * 16 + value % 10) as u32
    }
    let mut cpu = M68k::default();
    for dst in 0..100 {
        for src in 0..100 {
            for x in [0, 1] {
                for (add, total) in [(true, dst + src + x), (false, dst - src - x)] {
                    cpu.sr = Z | if x == 1 { X } else { 0 };
                    let value = cpu.decimal(add, packed(dst), packed(src));
                    let expected = packed(total.rem_euclid(100));
                    assert_eq!(value, expected);
                    assert_eq!(cpu.sr & Z != 0, expected == 0);
                    let carry = !(0..100).contains(&total);
                    assert_eq!(cpu.sr & (X | C), if carry { X | C } else { 0 });
                }
            }
        }
    }
}

#[test]
fn packed_decimal_corrections_and_gx_undefined_flags() {
    let mut cpu = M68k::default();
    for (add, dst, src, before, value, flags) in [
        (true, 0x79, 0, X, 0x80, N | V),
        (true, 0x99, 0x99, X, 0x99, N | X | C | V),
        (false, 0, 0, X, 0x99, X | N | C),
        (false, 0x80, 1, 0, 0x79, 0),
        (false, 0x10, 9, X, 0, 0),
        // Invalid digits: correction alone can borrow without a binary byte borrow.
        (false, 0x10, 0x0f, 0, 0xfb, X | N | C),
        (false, 0, 0x21, 0, 0x79, X | C | V),
    ] {
        cpu.sr = S | before;
        let result = cpu.decimal(add, dst, src);
        assert_eq!((result, cpu.sr), (value, S | flags), "{dst:x} {src:x}");
    }
}

#[test]
fn decimal_extend_and_sticky_zero_across_registers() {
    let (mut cpu, mut bus) = setup(&[0xc101, 0xc503, 0xc905]); // ABCD D1,D0; D3,D2; D5,D4
    cpu.r[0] = 0xff00_0099;
    cpu.r[1] = 1;
    cpu.step(&mut bus);
    assert_eq!((cpu.r[0], cpu.sr & CCR), (0xff00_0000, X | C | Z));
    cpu.step(&mut bus);
    assert_eq!((cpu.r[2], cpu.sr & CCR), (1, 0));
    cpu.step(&mut bus);
    assert_eq!(cpu.sr & Z, 0);
}

#[test]
fn division_overflow_and_zero_divisor_keep_destination() {
    let (mut cpu, mut bus) = setup(&[0x80c1, 0x80c2]); // DIVU.W D1,D0; D2,D0
    cpu.r[0] = 0x10000;
    cpu.r[1] = 1;
    bus.words(20, &[0, 0x400]);
    cpu.step(&mut bus);
    assert_eq!((cpu.sr & CCR, cpu.ticks), (V | N | Z, 50 * CLOCK));
    cpu.step(&mut bus);
    assert_eq!((cpu.r[0], cpu.pc, cpu.ticks), (0x10000, 0x400, 88 * CLOCK));
    assert_eq!(bus.word(0x7fe), 0x104);
}

#[test]
fn faulting_rts_commits_user_pop_then_stacks_address_frame_on_supervisor_stack() {
    let (mut cpu, mut bus) = setup(&[0x4e75, 0x7005]);
    cpu.other_sp = 0x601;
    cpu.set_sr(0x8001);
    bus.words(12, &[0, 0x300]);
    bus.words(0x300, &[0x508f, 0x4e73]); // discard address details; RTE
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.pc, cpu.sr, cpu.r[SP], cpu.other_sp),
        (0x300, S | C, 0x7f2, 0x605)
    );
    assert_eq!(cpu.ticks, 74 * CLOCK); // address error cancels the RTS base cost
    let at = 40 * CLOCK;
    assert_eq!(
        bus.events,
        [
            (at, Read16(0x100)),
            (at, Read16(0x102)),
            (at, Write16(0x7fc, 0)),
            (at, Write16(0x7fe, 0x102)),
            (at, Write16(0x7fa, 0x8001)),
            (at, Write16(0x7f8, 0x4e75)),
            (at, Write16(0x7f4, 0)),
            (at, Write16(0x7f6, 0x601)),
            (at, Write16(0x7f2, 0x11)),
            (at, Read16(12)),
            (at, Read16(14)),
        ]
    );
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert!(!cpu.address_frame);
    assert_eq!(
        (cpu.pc, cpu.sr, cpu.r[SP], cpu.other_sp),
        (0x102, 0x8001, 0x605, 0x800)
    );
    cpu.step(&mut bus);
    assert_eq!(cpu.r[0], 5);
}

#[test]
fn double_address_fault_halts_until_reset() {
    let (mut cpu, mut bus) = setup(&[0x3010]);
    cpu.r[8] = 1;
    cpu.r[SP] = 0x801;
    cpu.step(&mut bus);
    assert!(cpu.halted);
    let before = bus.events.len();
    cpu.step(&mut bus);
    assert_eq!(bus.events.len(), before);
    cpu.reset(&mut bus);
    assert!(!cpu.halted);
}

#[test]
fn base_cycles_and_illegal_encodings_match_gx() {
    // FNV-1a per line over GX m68ki_cycles / 7, substituting 255 for
    // m68k_op_illegal in m68ki_instruction_jump_table (not dynamic zero).
    let expected = [
        0xcc94e7cf4f1750ed,
        0x7c5f9f514a8b3e7d,
        0x87ff2dc00d718cdd,
        0x2e362fbb17aaddf5,
        0x3f232e7cf56f5ba2,
        0x8ab3a047aafbbec5,
        0x65a6b11f7cb89b25,
        0x723e23cdbcb5cb25,
        0x3ca9a482f9b4bd85,
        0x48db6bfad51eee25,
        0x215646dc29a3a325,
        0xf20ed91eeddc5a75,
        0x11f7fb1ef06decc5,
        0x48db6bfad51eee25,
        0xa1130720d6928a35,
        0x215646dc29a3a325,
    ];
    for (line, digest) in expected.into_iter().enumerate() {
        let mut hash = 0xcbf29ce484222325_u64;
        for low in 0..4096 {
            let op = (line as u16) << 12 | low;
            hash ^= u64::from(timing::cycles(op).unwrap_or(255));
            hash = hash.wrapping_mul(0x100000001b3);
        }
        assert_eq!(hash, digest, "line {line:x}");
    }
}

#[test]
fn extension_fetches_stop_at_branch_privilege_and_illegal_boundaries() {
    for (op, pc, cycles) in [
        (0x6600, 0x104, 12), // BNE.W not taken (Z set)
        (0x6000, 0x108, 10), // BRA.W from extension address
        (0x60ff, 0x101, 10), // -1, not a long extension on 68000
        (0x007c, 0x500, 34), // ORI to SR in user mode
        (0x00bc, 0x400, 34), // invalid long immediate destination
        (0x4e74, 0x400, 34), // RTD requires 68010
        (0x7100, 0x400, 34), // reserved MOVEQ bit
    ] {
        let (mut cpu, mut bus) = setup(&[op, 6, 0]);
        cpu.sr = Z;
        cpu.other_sp = 0x800;
        bus.words(16, &[0, 0x400]);
        bus.words(32, &[0, 0x500]);
        bus.events.clear();
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.ticks), (pc, (40 + cycles) * CLOCK), "{op:04x}");
        assert_eq!(
            bus.events.contains(&(40 * CLOCK, Read16(0x104))),
            op == 0x6000,
            "{op:04x}"
        );
    }
}

#[test]
fn move_consumes_both_long_extensions_before_writing() {
    // Overwrite the next opcode; its old value must already be prefetched.
    let (mut cpu, mut bus) = setup(&[0x23fc, 0x8123, 0x4567, 0, 0x10a, 0x70ff]);
    bus.events.clear();
    cpu.step(&mut bus);
    let at = 40 * CLOCK;
    assert_eq!(
        bus.events,
        [
            Read16(0x100),
            Read16(0x102),
            Read16(0x104),
            Read16(0x106),
            Read16(0x108),
            Read16(0x10a),
            Write16(0x10a, 0x8123),
            Write16(0x10c, 0x4567)
        ]
        .map(|event| (at, event))
    );
    assert_eq!((cpu.pc, cpu.ticks, cpu.sr & CCR), (0x10a, 68 * CLOCK, N));
    cpu.step(&mut bus);
    assert_eq!(cpu.r[0], u32::MAX);
}

#[test]
fn movep_uses_displacement_and_spaced_bytes_not_bit_operands() {
    let (mut cpu, mut bus) = setup(&[0x05cb, 0xfffd, 0x074b, 0xfffd]); // D2 -> d16(A3) -> D3
    cpu.r[2] = 0x12345678;
    cpu.r[11] = 0x304;
    bus.events.clear();
    cpu.step(&mut bus);
    let at = 40 * CLOCK;
    assert_eq!(
        bus.events,
        [
            Read16(0x100),
            Read16(0x102),
            Read16(0x104),
            Write8(0x301, 0x12),
            Write8(0x303, 0x34),
            Write8(0x305, 0x56),
            Write8(0x307, 0x78)
        ]
        .map(|event| (at, event))
    );
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.r[3], cpu.pc, cpu.ticks),
        (0x12345678, 0x108, 88 * CLOCK)
    );
}

#[test]
fn paired_modes_sequence_both_updates_on_the_same_register() {
    // ADDX.W -(A0),-(A0); CMPM.W (A0)+,(A0)+
    let (mut cpu, mut bus) = setup(&[0xd148, 0xb148]);
    cpu.r[8] = 0x304;
    bus.words(0x300, &[2, 3]);
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[8], bus.word(0x300)), (0x300, 5));
    cpu.step(&mut bus);
    assert_eq!((cpu.r[8], cpu.sr & CCR), (0x304, N | C));
    assert_eq!(
        bus.events,
        [
            (40 * CLOCK, Read16(0x100)),
            (40 * CLOCK, Read16(0x102)),
            (40 * CLOCK, Read16(0x302)),
            (40 * CLOCK, Read16(0x300)),
            (40 * CLOCK, Write16(0x300, 5)),
            (58 * CLOCK, Read16(0x104)),
            (58 * CLOCK, Read16(0x300)),
            (58 * CLOCK, Read16(0x302))
        ]
    );
}

#[test]
fn bit_index_wraps_at_register_or_memory_width_and_tests_old_value() {
    // BSET D1,D0; BCHG D1,(A0)+; BTST #31,D0
    let (mut cpu, mut bus) = setup(&[0x03c0, 0x0358, 0x0800, 31]);
    cpu.r[1] = 63;
    cpu.r[8] = 0x300;
    bus.bytes[0x300] = 0x81;
    let preserved = S | X | N | V | C;
    cpu.sr = preserved;
    let start = cpu.ticks;
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[0], cpu.sr), (0x8000_0000, preserved | Z));
    assert_eq!(cpu.ticks - start, 8 * CLOCK);
    let at = cpu.ticks;
    assert_eq!(
        bus.events.as_slice(),
        &[(start, Read16(0x100)), (start, Read16(0x102))]
    );
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[8], cpu.sr), (0x301, preserved));
    assert_eq!(
        bus.events,
        [Read16(0x104), Read8(0x300), Write8(0x300, 1)].map(|event| (at, event))
    );
    cpu.step(&mut bus);
    assert_eq!((cpu.r[0], cpu.sr), (0x8000_0000, preserved));
}

#[test]
fn dynamic_shifts_distinguish_zero_count_from_full_turns() {
    // D1 supplies the count, D0 the operand. Check X independently of C.
    for (op, count, input, before, value, flags) in [
        (0xe320, 0, 0x81, X | C | V, 0x81, N | X), // ASL.B
        (0xe320, 2, 0x40, 0, 0, Z | V | X | C),
        (0xe320, 8, 0x01, 0, 0, Z | V | X | C),
        (0xe320, 9, 0xff, 0, 0, Z | V),
        (0xe260, 63, 0x1234_8000, 0, 0x1234_ffff, N | X | C), // ASR.W
        (0xe2a8, 32, 0x8000_0000, 0, 0, Z | X | C),           // LSR.L
        (0xe3a8, 33, 1, X, 0, Z),                             // LSL.L
        (0xe230, 1, 0x02, X, 0x81, N),                        // ROXR.B
        (0xe230, 64, 0, X, 0, Z | X | C),
        (0xe330, 9, 0x80, X, 0x80, N | X | C),      // ROXL.B
        (0xe2b0, 33, 1, X, 1, X | C),               // ROXR.L
        (0xe3b0, 34, 0x8000_0000, 0, 0, Z | X | C), // ROXL.L
        (0xe238, 8, 0x80, 0, 0x80, N | C),          // ROR.B
        (0xe378, 17, 0x8000, 0, 1, C),              // ROL.W
        (0xe3b8, 0, 1, X | C, 1, X),                // ROL.L
    ] {
        let (mut cpu, mut bus) = setup(&[op]);
        cpu.r[0] = input;
        cpu.r[1] = count;
        cpu.sr = S | before;
        let start = cpu.ticks;
        cpu.step(&mut bus);
        // Timing uses the original six-bit count, not the reduced turn count.
        let base = if op & 0x80 == 0 { 6 } else { 8 };
        assert_eq!(
            cpu.ticks - start,
            u64::from(base + 2 * (count & 63)) * CLOCK
        );
        assert_eq!(
            (cpu.r[0], cpu.sr),
            (value, S | flags),
            "{op:04x} count={count}"
        );
    }
}

#[test]
fn shift_count_and_width_depend_on_register_or_memory_form() {
    // LSR.L #8,D1; ASR.W (A0)
    let (mut cpu, mut bus) = setup(&[0xe089, 0xe0d0]);
    cpu.r[1] = 0x81123456;
    cpu.r[8] = 0x300;
    bus.words(0x300, &[0x8001]);
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!((cpu.r[1], cpu.ticks), (0x811234, 64 * CLOCK));
    assert_eq!(
        bus.events.as_slice(),
        &[(40 * CLOCK, Read16(0x100)), (40 * CLOCK, Read16(0x102))]
    );
    bus.events.clear();
    cpu.step(&mut bus);
    assert_eq!(
        bus.events,
        [Read16(0x104), Read16(0x300), Write16(0x300, 0xc000)].map(|event| (64 * CLOCK, event))
    );
    assert_eq!((cpu.sr & CCR, cpu.ticks), (X | C | N, 76 * CLOCK));
}

#[test]
fn every_encoding_executes_or_vectors_and_advances_time() {
    let (_, mut bus) = setup(&[]);
    for op in 0..=u16::MAX {
        bus.words(0x100, &[op, 0, 0, 0, 0]);
        bus.events.clear();
        let mut cpu = M68k {
            pc: 0x100,
            sr: S,
            ..M68k::default()
        };
        cpu.r[SP] = 0x800;
        cpu.step(&mut bus);
        // In supervisor mode with no IRQ, only vector 4 sets this marker.
        // Every word admitted by the GX table must reach a checked handler.
        assert_eq!(
            cpu.non_instruction,
            timing::cycles(op).is_none(),
            "{op:04x}: pc={:08x} sr={:04x} bus={:?}",
            cpu.pc,
            cpu.sr,
            bus.events
        );
        if cpu.non_instruction {
            // GX vectors straight from the opcode. Prefetch reads $102,
            // but consuming even one extension would also fetch $104.
            assert!(
                !bus.events
                    .iter()
                    .any(|&(_, access)| access == Read16(0x104)),
                "{op:04x}"
            );
            assert_eq!(bus.word(0x7fe), 0x100, "{op:04x}: stacked PC");
            assert_eq!(cpu.ticks, 34 * CLOCK, "{op:04x}");
        }
        assert!(
            cpu.ticks >= 4 * CLOCK && cpu.ticks <= 160 * CLOCK,
            "{op:04x}: ticks={} pc={:08x} sr={:04x} bus={:?}",
            cpu.ticks,
            cpu.pc,
            cpu.sr,
            bus.events
        );
    }
}

#[test]
fn interrupt_enabled_by_word_move_allows_one_more_instruction() {
    let (mut cpu, mut bus) = setup(&[0x3080, 0x7001, 0x7002]); // MOVE.W D0,(A0); MOVEQ; MOVEQ
    cpu.r[8] = 0x400;
    cpu.set_sr(S);
    cpu.refresh = 48 * CLOCK;
    bus.irq_on_write = Some((0x400, 4));
    bus.words(28 * 4, &[0, 0x500]);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    // GX samples the E-clock at cycle 48, then charges MOVEQ after IACK.
    assert_eq!(bus.word(0x7fe), 0x104);
    assert_eq!(cpu.refresh, 48 * CLOCK);
    assert_eq!((cpu.r[0], cpu.pc, bus.level), (1, 0x500, 0));
    assert_eq!(cpu.ticks, (48 + 52 + 4) * CLOCK);
}

#[test]
fn delayed_irq_samples_e_clock_before_jsr_base_cycles() {
    let (mut cpu, mut bus) = setup(&[0x3080, 0x4eba, 0x0010]); // MOVE.W D0,(A0); JSR d16(PC)
    cpu.r[8] = 0x400;
    cpu.set_sr(S);
    bus.irq_on_write = Some((0x400, 4));
    bus.words(28 * 4, &[0, 0x500]);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(cpu.pc, 0x500);
    assert_eq!(bus.word(0x7fe), 0x106); // JSR return address
    assert_eq!(bus.word(0x7fa), 0x114); // IRQ resumes at the JSR target
    assert_eq!(cpu.ticks, (48 + 52 + 18) * CLOCK);
}

#[test]
fn conditional_instructions_agree_on_all_flag_combinations() {
    for flags in 0..=15 {
        let (n, z, v, c) = (
            flags & N != 0,
            flags & Z != 0,
            flags & V != 0,
            flags & C != 0,
        );
        let conditions = [
            true,
            false,
            !c && !z,
            c || z,
            !c,
            c,
            !z,
            z,
            !v,
            v,
            !n,
            n,
            n == v,
            n != v,
            !z && n == v,
            z || n != v,
        ];
        for (cc, yes) in conditions.into_iter().enumerate() {
            let field = (cc as u16) << 8;
            let (mut cpu, mut bus) = setup(&[0x50c8 | field, 6, 0x7001]);
            cpu.sr = S | X | flags;
            cpu.r[0] = 2;
            bus.events.clear();
            cpu.step(&mut bus);
            let expected = if yes {
                (0x104, 2, 52 * CLOCK)
            } else {
                (0x108, 1, 50 * CLOCK)
            };
            assert_eq!(
                (cpu.pc, cpu.r[0], cpu.ticks),
                expected,
                "DB{cc:x} flags={flags:x}"
            );
            assert_eq!(bus.events.contains(&(40 * CLOCK, Read16(0x104))), !yes);
            assert_eq!(cpu.sr, S | X | flags);

            let (mut cpu, mut bus) = setup(&[0x50c0 | field]); // Scc D0
            cpu.sr = S | X | flags;
            cpu.r[0] = 0x1234_5678;
            cpu.step(&mut bus);
            let cycles = if yes { 6 } else { 4 };
            let result = if yes { 0x1234_56ff } else { 0x1234_5600 };
            assert_eq!(
                (cpu.r[0], cpu.sr, cpu.ticks),
                (result, S | X | flags, (40 + cycles) * CLOCK),
                "S{cc:x} flags={flags:x}"
            );

            if cc != 1 {
                // BSR replaces BF.
                let (mut cpu, mut bus) = setup(&[0x6004 | field, 0x7001, 0, 0x7002]);
                cpu.sr = S | X | flags;
                cpu.step(&mut bus);
                assert_eq!(cpu.sr, S | X | flags);
                cpu.step(&mut bus);
                let expected = if yes {
                    (2, 54 * CLOCK)
                } else {
                    (1, 52 * CLOCK)
                };
                assert_eq!((cpu.r[0], cpu.ticks), expected, "B{cc:x} flags={flags:x}");
            }
        }
    }
}

#[test]
fn word_bsr_stacks_after_extension_and_rts_refetches_the_return_target() {
    let (mut cpu, mut bus) = setup(&[0x6100, 6, 0x7001, 0, 0x4e75]);
    bus.events.clear();
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.r[SP], cpu.ticks), (0x104, 0x800, 74 * CLOCK));
    cpu.step(&mut bus);
    assert_eq!(cpu.r[0], 1);
    assert_eq!(
        bus.events,
        [
            (40 * CLOCK, Read16(0x100)),
            (40 * CLOCK, Read16(0x102)),
            (40 * CLOCK, Read16(0x104)),
            (40 * CLOCK, Write16(0x7fc, 0)),
            (40 * CLOCK, Write16(0x7fe, 0x104)),
            (58 * CLOCK, Read16(0x108)),
            (58 * CLOCK, Read16(0x10a)),
            (58 * CLOCK, Read16(0x7fc)),
            (58 * CLOCK, Read16(0x7fe)),
            (74 * CLOCK, Read16(0x104)),
            (74 * CLOCK, Read16(0x106)),
        ]
    );
}

#[test]
fn dbra_uses_extension_address_and_expires_on_minus_one() {
    let (mut cpu, mut bus) = setup(&[0x51c8, 0xfffe]);
    cpu.r[0] = 0x1234_0001;
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.r[0], cpu.pc, cpu.ticks),
        (0x1234_0000, 0x100, 50 * CLOCK)
    );
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.r[0], cpu.pc, cpu.ticks),
        (0x1234_ffff, 0x104, 64 * CLOCK)
    );
}

#[test]
fn check_and_overflow_traps_resume_after_the_complete_instruction() {
    for (program, vector, return_pc, cost) in [
        ([0x41bc, 3, 0x7201], 6, 0x104, 42), // CHK #3,D0: 4 EA cycles + 38
        ([0x4e76, 0x7201, 0], 7, 0x102, 34), // TRAPV
    ] {
        let (mut cpu, mut bus) = setup(&program);
        bus.words(vector * 4, &[0, 0x500]);
        bus.words(0x500, &[0x4e73]);
        cpu.r[0] = 4;
        cpu.sr = S | V;
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.ticks), (0x500, (40 + cost) * CLOCK));
        assert_eq!(bus.word(0x7fe), return_pc);
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, u32::from(return_pc));
        cpu.step(&mut bus);
        assert_eq!(cpu.r[1], 1);
    }
}

#[test]
fn trap_and_illegal_stack_different_return_addresses() {
    for (opcode, vector, pc) in [
        (0x4e4f, 47, 0x102),
        (0x4afc, 4, 0x100),
        (0xa111, 10, 0x100),
        (0xf222, 11, 0x100),
    ] {
        let (mut cpu, mut bus) = setup(&[opcode]);
        bus.words(vector * 4, &[0, 0x500]);
        cpu.step(&mut bus);
        assert_eq!(
            (cpu.pc, cpu.ticks, bus.word(0x7fe)),
            (0x500, 74 * CLOCK, pc)
        );
    }
}
