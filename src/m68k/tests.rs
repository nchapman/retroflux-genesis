use super::*;

#[derive(Clone, Default)]
struct Ram {
    bytes: Vec<u8>,
    level: u8,
    irq_on_write: Option<(u32, u8)>,
    reads: Vec<(u64, u32)>,
    writes: Vec<(u64, u32, u16)>,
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
    fn read8(&mut self, at: u64, a: u32) -> u8 {
        self.reads.push((at, a));
        self.bytes[a as usize & 0xfff]
    }

    fn read16(&mut self, at: u64, a: u32) -> u16 {
        self.reads.push((at, a));
        self.word(a as usize & 0xfff)
    }

    fn write8(&mut self, at: u64, a: u32, v: u8) {
        self.writes.push((at, a, v.into()));
        self.bytes[a as usize & 0xfff] = v;
    }

    fn write16(&mut self, at: u64, a: u32, v: u16) {
        if let Some((addr, level)) = self.irq_on_write
            && a == addr
        {
            self.level = level;
        }
        self.writes.push((at, a, v));
        self.words(a as usize & 0xfff, &[v]);
    }

    fn irq(&self) -> u8 {
        self.level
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
    cpu.step(&mut bus);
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
fn reset_prefetch_and_checkpoint_preserve_next_bus_access() {
    let (mut cpu, mut bus) = setup(&[0x7001, 0x5280, 0x4e71]); // MOVEQ; ADDQ.L; NOP
    assert_eq!(
        (cpu.pc, cpu.r[SP], cpu.sr, cpu.ticks),
        (0x100, 0x800, 0x2704, 40 * CLOCK)
    );
    assert_eq!(bus.reads, [(0, 0), (0, 2), (0, 4), (0, 6), (0, 8)]);
    cpu.step(&mut bus);
    bus.words(0x102, &[0x70ff]); // The second opcode was already prefetched.
    let mut state = [0; M68k::SIZE];
    retroflux_state::encode(&cpu, &mut state).unwrap();
    let mut restored: M68k = retroflux_state::decode(&state).unwrap();
    let mut other = bus.clone();
    cpu.step(&mut bus);
    restored.step(&mut other);
    assert_eq!((restored.r[0], restored.ticks), (2, 52 * CLOCK));
    assert_eq!(bus.reads, other.reads);
    assert_eq!(bus.reads.last(), Some(&(44 * CLOCK, 0x104)));
    *state.last_mut().unwrap() = 8;
    assert!(retroflux_state::decode::<M68k>(&state).is_err());
}

#[test]
fn move_long_predecrement_wraps_bus_and_refresh_precedes_data() {
    let (mut cpu, mut bus) = setup(&[0x2100]); // MOVE.L D0,-(A0)
    cpu.r[0] = 0x12345678;
    cpu.r[8] = 2;
    cpu.ticks = REFRESH;
    cpu.step(&mut bus);
    assert_eq!(cpu.r[8], 0xffff_fffe);
    let at = REFRESH + 2 * CLOCK;
    assert_eq!(bus.writes, [(at, 0, 0x5678), (at, 0xff_fffe, 0x1234)]);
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
fn double_address_fault_halts_until_reset() {
    let (mut cpu, mut bus) = setup(&[0x3010]);
    cpu.r[8] = 1;
    cpu.r[SP] = 0x801;
    cpu.step(&mut bus);
    assert!(cpu.halted);
    let before = bus.reads.len();
    cpu.step(&mut bus);
    assert_eq!(bus.reads.len(), before);
    cpu.reset(&mut bus);
    assert!(!cpu.halted);
}

#[test]
fn every_encoding_executes_or_vectors_and_advances_time() {
    let (_, mut bus) = setup(&[]);
    for op in 0..=u16::MAX {
        bus.words(0x100, &[op, 0, 0, 0, 0]);
        bus.reads.clear();
        bus.writes.clear();
        let mut cpu = M68k {
            pc: 0x100,
            sr: S,
            ..M68k::default()
        };
        cpu.r[SP] = 0x800;
        cpu.step(&mut bus);
        assert!(
            cpu.ticks >= 4 * CLOCK && cpu.ticks <= 160 * CLOCK,
            "{op:04x}"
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
