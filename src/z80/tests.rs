use super::*;

struct TestBus {
    memory: Vec<u8>,
    irq: bool,
    last_read: u64,
    inputs: Vec<(u64, u16)>,
    outputs: Vec<(u64, u16, u8)>,
    writes: Vec<(u64, u16, u8)>,
}

impl TestBus {
    fn new(code: &[u8]) -> Self {
        let mut memory = vec![0; 65536];
        memory[..code.len()].copy_from_slice(code);
        Self {
            memory,
            irq: false,
            last_read: 0,
            inputs: vec![],
            outputs: vec![],
            writes: vec![],
        }
    }
}

impl Bus for TestBus {
    fn read(&mut self, at: u64, addr: u16) -> u8 {
        self.last_read = at;
        self.memory[usize::from(addr)]
    }
    fn write(&mut self, at: u64, addr: u16, value: u8) {
        self.writes.push((at, addr, value));
        self.memory[usize::from(addr)] = value;
    }
    fn input(&mut self, at: u64, port: u16) -> u8 {
        self.inputs.push((at, port));
        0x81
    }
    fn output(&mut self, at: u64, port: u16, value: u8) {
        self.outputs.push((at, port, value));
    }
    fn irq(&self) -> bool {
        self.irq
    }
}

#[test]
fn bit_samples_memory_mapped_busy_at_the_last_t_state() {
    let mut bus = TestBus::new(&[0xcb, 0x7e]);
    let mut cpu = Z80 {
        hl: 0x4000,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!(bus.last_read, 12 * 15);
    assert_eq!(cpu.ticks, bus.last_read);
}

#[test]
fn ei_defers_irq_through_halt_and_stacks_the_following_address() {
    let mut bus = TestBus::new(&[0xfb, 0x76]);
    bus.irq = true;
    let mut cpu = Z80::default();
    cpu.set_stack(0xdff0);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert!(cpu.halted);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.sp, cpu.ticks), (0x38, 0xdfee, 21 * 15));
    assert!(!cpu.halted && !cpu.iff1 && !cpu.iff2);
    assert_eq!(bus.writes, [(18 * 15, 0xdfef, 0), (21 * 15, 0xdfee, 2)]);
}

#[test]
fn nmi_survives_snapshot_and_retn_restores_irq_enable() {
    let mut bus = TestBus::new(&[0x76]);
    bus.memory[0x66..0x68].copy_from_slice(&[0xed, 0x45]);
    let mut cpu = Z80 {
        iff1: true,
        iff2: true,
        im: 1,
        shadow: [1, 2, 3, 4],
        r: 0xfe,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(cpu.r, 0x80);
    bus.irq = true;
    cpu.nmi();
    let mut bytes = [0; Z80::SIZE];
    state::encode(&cpu, &mut bytes).unwrap();
    let mut restored: Z80 = state::decode(&bytes).unwrap();
    assert_eq!(cpu, restored);
    restored.step(&mut bus);
    assert_eq!((restored.pc, restored.ticks), (0x66, 19 * 15));
    assert!(!restored.iff1 && restored.iff2);
    restored.step(&mut bus);
    assert_eq!(restored.pc, 1);
    restored.step(&mut bus);
    assert_eq!((restored.pc, restored.ticks), (0x38, 46 * 15));
    bytes[Z80::SIZE - 6] = 3;
    assert!(state::decode::<Z80>(&bytes).is_err());
}

#[test]
fn im2_vector_wraps_at_top_of_address_space() {
    let mut bus = TestBus::new(&[0x12]);
    bus.memory[0xffff] = 0x34;
    bus.irq = true;
    let mut cpu = Z80 {
        sp: 0x8000,
        im: 2,
        i: 0xff,
        iff1: true,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.ticks), (0x1234, 0x1234, 19 * 15));
}

#[test]
fn indexed_cb_copies_to_plain_register_and_bit_uses_address_flags() {
    // RLC (IY-1),H; BIT 0,(IX-2) (undocumented register field ignored).
    let mut bus = TestBus::new(&[0xdd, 0xfd, 0xcb, 0xff, 0x04, 0xdd, 0xcb, 0xfe, 0x40]);
    bus.memory[0xffff] = 0x80;
    let mut cpu = Z80 {
        ix: 0x2802,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!((cpu.hl, cpu.iy, cpu.r, cpu.f), (0x100, 0, 2, C));
    assert_eq!(bus.writes, [(27 * 15, 0xffff, 1)]);
    cpu.step(&mut bus);
    assert_eq!(cpu.f, XY | H | PV | Z | C);
    assert_eq!((cpu.r, cpu.ticks), (4, 47 * 15));
    assert_eq!(bus.writes.len(), 1);
}

#[test]
fn inir_samples_before_write_and_otir_uses_decremented_b() {
    let mut bus = TestBus::new(&[0xed, 0xb2, 0xed, 0xb3]);
    let mut cpu = Z80 {
        ticks: 123,
        bc: 0x02be,
        hl: 0x4000,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.ticks), (0, 123 + 25 * 15));
    cpu.step(&mut bus);
    assert_eq!(bus.inputs, [(123 + 16 * 15, 0x2be), (123 + 41 * 15, 0x1be)]);
    assert_eq!(
        bus.writes,
        [(123 + 20 * 15, 0x4000, 0x81), (123 + 45 * 15, 0x4001, 0x81)]
    );
    assert_eq!(cpu.f, Z | N | H | C | PV);
    cpu.hl = 0x4000;
    cpu.bc = 0x02bf;
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(
        bus.outputs,
        [(123 + 61 * 15, 0x1bf, 0x81), (123 + 82 * 15, 0xbf, 0x81)]
    );
    assert_eq!(cpu.pc, 4);
}

#[test]
fn repeating_copy_is_interruptible_after_each_byte() {
    let mut bus = TestBus::new(&[0xed, 0xb0]);
    bus.memory[0x1000] = 0x0a;
    let mut cpu = Z80 {
        hl: 0x1000,
        de: 0x2000,
        bc: 2,
        iff1: true,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.f, cpu.wz, cpu.bc, cpu.ticks),
        (Z | PV | XY, 1, 1, 21 * 15)
    );
    bus.irq = true;
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.de, bus.memory[0x2000]), (0x38, 0x2001, 10));
}

#[test]
fn decimal_adjust_overflow_and_compare_operand_flags() {
    let mut bus = TestBus::new(&[0x3e, 0x79, 0xc6, 0x21, 0x27, 0xfe, 0x28]);
    let mut cpu = Z80::default();
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!((cpu.a, cpu.f), (0x9a, S | 8 | PV));
    cpu.step(&mut bus);
    assert_eq!((cpu.a, cpu.f), (0, Z | H | PV | C));
    cpu.step(&mut bus);
    assert_eq!((cpu.a, cpu.f), (0, S | XY | H | N | C));
}

#[test]
fn prefix_only_memory_yields_to_machine() {
    let mut bus = TestBus::new(&[]);
    bus.memory.fill(0xdd);
    let mut cpu = Z80 {
        pc: 0x4567,
        r: 0xfe,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.r, cpu.ticks), (0x4567, 0x80, 65536 * 4 * 15));
}
