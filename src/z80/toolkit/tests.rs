//! Rust regression tests for Genesis Plus GX core/z80/z80.c at
//! 51348f65738b0c75f4b8b4488fbc67645e3769af (Juergen Buchmueller, Eke-Eke).
//! See ../../z80.rs for the non-commercial freeware notice and GX terms.

use crate::z80::*;
use Event::*;

#[derive(Debug, PartialEq, Eq)]
enum Event {
    DataPhase(u64),
    Fetch(u64, u16, u8),
    Read(u64, u16, u8),
    Write(u64, u16, u8),
    Input(u64, u16, u8),
    Output(u64, u16, u8),
}

struct TestBus<'a> {
    origin: u16,
    code: &'a [u8],
    events: Vec<Event>,
    irq: bool,
}

impl<'a> TestBus<'a> {
    fn new(origin: u16, code: &'a [u8]) -> Self {
        Self {
            origin,
            code,
            events: vec![],
            irq: false,
        }
    }

    fn memory(&self, addr: u16) -> u8 {
        for event in self.events.iter().rev() {
            if let Write(_, a, value) = *event
                && a == addr
            {
                return value;
            }
        }
        let [hi, lo] = addr.to_be_bytes();
        self.code
            .get(usize::from(addr.wrapping_sub(self.origin)))
            .copied()
            .unwrap_or(hi.rotate_left(3) ^ lo ^ 0xa5)
    }
}

impl Bus for TestBus<'_> {
    fn data_phase(&mut self, at: u64) {
        self.events.push(DataPhase(at));
    }

    fn fetch(&mut self, at: u64, addr: u16) -> u8 {
        let value = self.memory(addr);
        self.events.push(Fetch(at, addr, value));
        value
    }

    fn read(&mut self, at: u64, addr: u16) -> u8 {
        let value = self.memory(addr);
        self.events.push(Read(at, addr, value));
        value
    }

    fn write(&mut self, at: u64, addr: u16, value: u8) {
        self.events.push(Write(at, addr, value));
    }

    fn input(&mut self, at: u64, port: u16) -> u8 {
        let [hi, lo] = port.to_be_bytes();
        let value = hi ^ lo.rotate_right(1) ^ 0x81;
        self.events.push(Input(at, port, value));
        value
    }

    fn output(&mut self, at: u64, port: u16, value: u8) {
        self.events.push(Output(at, port, value));
    }

    fn irq(&self) -> bool {
        self.irq
    }
}

fn registers() -> Z80 {
    Z80 {
        ticks: 12347,
        pc: 0x4567,
        sp: 0xdffe,
        a: 0x9a,
        f: 0x81,
        bc: 0x02be,
        de: 0x7fff,
        hl: 0x80f1,
        ix: 0x2803,
        iy: 0x17fe,
        wz: 0x2bcd,
        shadow: [0x1357, 0x2468, 0xabcd, 0xfe01],
        i: 0xe3,
        r: 0xfe,
        im: 2,
        iff2: true,
        ..Z80::default()
    }
}

// Freeze the fe4680d sweep: encoded CPU state followed by ordered transfer records
// (kind, master tick, address, byte). No host layout or Debug formatting in the digest.
fn fingerprint(hash: &mut blake3::Hasher, cpu: &Z80, events: &[Event]) {
    let mut bytes = [0; Z80::SIZE];
    state::encode(cpu, &mut bytes).unwrap();
    hash.update(&bytes);
    hash.update(&[events.len().try_into().unwrap()]);
    for event in events {
        let (kind, tick, addr, value) = match *event {
            DataPhase(t) => (0, t, 0, 0),
            Fetch(t, a, v) => (1, t, a, v),
            Read(t, a, v) => (2, t, a, v),
            Write(t, a, v) => (3, t, a, v),
            Input(t, a, v) => (4, t, a, v),
            Output(t, a, v) => (5, t, a, v),
        };
        hash.update(&[kind]);
        hash.update(&tick.to_le_bytes());
        hash.update(&addr.to_le_bytes());
        hash.update(&[value]);
    }
}

#[test]
fn every_byte_in_all_seven_opcode_spaces() {
    let mut hashes: [blake3::Hasher; 7] = std::array::from_fn(|_| blake3::Hasher::new());
    // Vary conditions, DJNZ outcomes and PC, SP, refresh and tick boundaries.
    for (initial, d) in [
        (registers(), 0xff),
        (
            Z80 {
                f: 0x41,
                a: 0x80,
                bc: 0x0100,
                sp: 1,
                ix: 1,
                r: 0x7f,
                ..registers()
            },
            0x80,
        ),
        (
            Z80 {
                f: 0xff,
                a: 0xff,
                pc: 0xfffe,
                iy: 0xffc0,
                hl: 0xffff,
                ticks: u64::MAX - 100,
                ..registers()
            },
            0x7f,
        ),
        (
            Z80 {
                f: 0,
                sp: 0xffff,
                ..Z80::default()
            },
            0,
        ),
    ] {
        for op in 0..=u8::MAX {
            let prefixes = [
                &[][..],
                &[0xcb],
                &[0xed],
                &[0xdd],
                &[0xfd],
                &[0xdd, 0xcb, d],
                &[0xfd, 0xcb, d],
            ];
            for (hash, prefix) in hashes.iter_mut().zip(prefixes) {
                let mut code = [0; 7];
                code[..prefix.len()].copy_from_slice(prefix);
                code[prefix.len()..prefix.len() + 4].copy_from_slice(&[op, d, 0xff, 0x35]);
                let mut bus = TestBus::new(initial.pc, &code[..prefix.len() + 4]);
                let mut cpu = initial.clone();
                cpu.step(&mut bus);
                fingerprint(hash, &cpu, &bus.events);
            }
        }
    }
    let expected = [
        (
            "base",
            "b8e9da13e0b71fd3d86500194a6dafe8e627fbc5f7303b4a23364c3d81d0446e",
        ),
        (
            "CB",
            "2baf56245c9a34cda954064e6e3945a9cd154a1229ad52510acd7229cb47a872",
        ),
        (
            "ED",
            "6dd2a57884c3177ad2d8278a753057a5dd976e31adb1dbecb8f49a8fdd85d53d",
        ),
        (
            "DD",
            "956a679010d43a5c95e2431946c63f6046993d29014f9065a5596d30d75fcfb7",
        ),
        (
            "FD",
            "5e5584fa7ae52b52780b1804d870bcb88e291e4a71e80316b68bef1ae3813be2",
        ),
        (
            "DDCB",
            "a7e4f64fb16763f42a51b1f112375a7366cfb921f134e069f0081063276737a9",
        ),
        (
            "FDCB",
            "d8ef9edca80876542a935d80cc76494a8dbe9edf29d93b338b9fd30309ae3c67",
        ),
    ];
    for (hash, (space, digest)) in hashes.iter().zip(expected) {
        assert_eq!(hash.finalize().to_hex().as_str(), digest, "{space}");
    }
}

#[test]
fn mixed_prefixes_select_the_last_index_and_displacement_keeps_plain_hl() {
    let mut cpu = Z80 {
        ticks: 0,
        pc: 0,
        ..registers()
    };
    let mut bus = TestBus::new(0, &[0xdd, 0xfd, 0xfd, 0x66, 0x7f, 0xfd, 0xdd, 0x75, 0x80]);
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.r, cpu.wz, cpu.hl, cpu.iy),
        (0x80, 0x187d, 0x18f1, 0x17fe)
    );
    cpu.step(&mut bus);
    assert_eq!((cpu.r, cpu.wz, cpu.ix), (0x82, 0x2783, 0x2803));
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0, 0xdd),
            Fetch(120, 1, 0xfd),
            Fetch(180, 2, 0xfd),
            Fetch(240, 3, 0x66),
            Fetch(285, 4, 0x7f),
            Read(405, 0x187d, 0x18),
            Fetch(465, 5, 0xfd),
            Fetch(525, 6, 0xdd),
            Fetch(585, 7, 0x75),
            Fetch(630, 8, 0x80),
            Write(750, 0x2783, 0xf1),
        ]
    );
}

#[test]
fn index_halves_charge_once_even_when_both_operands_use_the_index() {
    // LD IXH,n; LD IXL,IXH; ADD A,IXL
    let mut bus = TestBus::new(0, &[0xdd, 0x26, 0x37, 0xdd, 0x6c, 0xdd, 0x85]);
    let mut cpu = Z80 {
        hl: 0x1234,
        ix: 0x5678,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!(cpu.ix, 0x3778);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.ix, cpu.hl, cpu.a, cpu.ticks),
        (0x3737, 0x1234, 0x37, 450)
    );
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0, 0xdd),
            Fetch(120, 1, 0x26),
            Fetch(180, 2, 0x37),
            Fetch(240, 3, 0xdd),
            Fetch(300, 4, 0x6c),
            Fetch(375, 5, 0xdd),
            Fetch(435, 6, 0x85),
        ]
    );
}

#[test]
fn indexed_inc_reuses_the_wrapped_address_after_the_internal_cycle() {
    let mut bus = TestBus::new(0, &[0xfd, 0x34, 0x80]);
    let mut cpu = Z80 {
        iy: 0x7f,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.iy), (3, 0xffff, 0x7f));
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0, 0xfd),
            Fetch(120, 1, 0x34),
            Fetch(165, 2, 0x80),
            Read(285, 0xffff, 0xa5),
            Write(345, 0xffff, 0xa6),
        ]
    );
}

#[test]
fn indexed_bit_aliases_only_read_and_never_copy_to_registers() {
    for op in 0x40..=0x47 {
        let code = [0xdd, 0xcb, 0xfd, op];
        let mut cpu = Z80 {
            pc: 0,
            ticks: 0,
            ..registers()
        };
        let mut bus = TestBus::new(0, &code);
        cpu.step(&mut bus);
        assert_eq!(
            cpu,
            Z80 {
                pc: 4,
                ticks: 300,
                r: 0x80,
                wz: 0x2800,
                f: XY | Z | H | PV | C,
                ..registers()
            },
            "DD CB FD {op:02x}"
        );
        assert_eq!(
            bus.events,
            [
                Fetch(60, 0, 0xdd),
                Fetch(120, 1, 0xcb),
                Fetch(165, 2, 0xfd),
                Fetch(210, 3, op),
                Read(300, 0x2800, 0xe4),
            ]
        );
    }
}

#[test]
fn indexed_cb_fetches_displacement_then_opcode_without_refresh() {
    let mut cpu = Z80 {
        ticks: 0,
        pc: 0,
        ..registers()
    };
    let mut bus = TestBus::new(0, &[0xdd, 0xfd, 0xdd, 0xcb, 0xfd, 0x04]);
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.r, cpu.wz, cpu.hl, cpu.ix),
        (0x80, 0x2800, 0xc9f1, 0x2803)
    );
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0, 0xdd),
            Fetch(120, 1, 0xfd),
            Fetch(180, 2, 0xdd),
            Fetch(240, 3, 0xcb),
            Fetch(285, 4, 0xfd),
            Fetch(330, 5, 0x04),
            Read(420, 0x2800, 0xe4),
            Write(465, 0x2800, 0xc9),
        ]
    );
}

#[test]
fn ed_port_selector_six_discards_input_and_outputs_zero_without_touching_memory() {
    let mut bus = TestBus::new(0, &[0xed, 0x70, 0xed, 0x71]);
    let mut cpu = Z80 {
        a: 0x55,
        hl: 0x1000,
        f: C,
        ..Z80::default()
    };
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!((cpu.a, cpu.hl, cpu.f), (0x55, 0x1000, S | PV | C));
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0, 0xed),
            Fetch(120, 1, 0x70),
            Input(180, 0, 0x81),
            Fetch(240, 2, 0xed),
            Fetch(300, 3, 0x71),
            Output(360, 0, 0),
        ]
    );
}

#[test]
fn ed_ignores_the_index_and_charges_a_further_refresh() {
    let mut cpu = Z80 {
        ticks: 0,
        pc: 0,
        ..registers()
    };
    let mut bus = TestBus::new(
        0,
        &[0xfd, 0xdd, 0xed, 0x5f, 0xdd, 0xfd, 0xed, 0x63, 0xff, 0xff],
    );
    cpu.step(&mut bus);
    assert_eq!((cpu.a, cpu.r, cpu.ticks), (0x81, 0x81, 17 * 15));
    cpu.step(&mut bus);
    assert_eq!(
        &bus.events[10..],
        &[
            DataPhase(675),
            Write(630, 0xffff, 0xf1),
            Write(675, 0, 0x80)
        ]
    );
}

#[test]
fn prefixed_ed_mode_aliases_and_holes_preserve_everything_else() {
    // GX ed:46..7e includes two encodings of IM 0 in each group of four.
    for initial in 0..=2 {
        for op in 0..=u8::MAX {
            let im = match op {
                0x46 | 0x4e | 0x66 | 0x6e => 0,
                0x56 | 0x76 => 1,
                0x5e | 0x7e => 2,
                0x00..=0x3f
                | 0x77
                | 0x7f..=0x9f
                | 0xa4..=0xa7
                | 0xac..=0xaf
                | 0xb4..=0xb7
                | 0xbc..=0xff => initial,
                _ => continue,
            };
            let code = [0xdd, 0xfd, 0xed, op];
            let mut cpu = Z80 {
                im: initial,
                ..registers()
            };
            let mut bus = TestBus::new(cpu.pc, &code);
            cpu.step(&mut bus);
            assert_eq!(
                cpu,
                Z80 {
                    pc: 0x456b,
                    ticks: 12347 + 16 * 15,
                    r: 0x81,
                    im,
                    ..registers()
                },
                "DD FD ED {op:02X} from IM {initial}: {:?}",
                bus.events
            );
            assert_eq!(
                bus.events,
                [
                    Fetch(12347 + 60, 0x4567, 0xdd),
                    Fetch(12347 + 120, 0x4568, 0xfd),
                    Fetch(12347 + 180, 0x4569, 0xed),
                    Fetch(12347 + 240, 0x456a, op),
                ],
                "DD FD ED {op:02X} from IM {initial}: {cpu:?}"
            );
        }
    }
}

#[test]
fn indexed_store_overwrites_the_next_opcode_across_pc_wrap() {
    let mut cpu = Z80 {
        pc: 0xfffc,
        ix: 1,
        ticks: 0,
        ..registers()
    };
    let mut bus = TestBus::new(cpu.pc, &[0xdd, 0x36, 0xff, 0x76, 0]);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert!(cpu.halted);
    assert_eq!((cpu.pc, cpu.r), (1, 0x82));
    assert_eq!(
        &bus.events[4..],
        &[
            Write(285, 0, 0x76),
            Fetch(345, 0, 0x76),
            Fetch(405, 0, 0x76)
        ]
    );
}

#[test]
fn conditional_jumps_calls_and_returns_share_flag_polarity_not_bus_cycles() {
    // One set of flags takes the entire path; its complement falls through.
    for (jp, call, ret, flags) in [
        (0xc2, 0xc4, 0xc0, !Z),
        (0xca, 0xcc, 0xc8, Z),
        (0xd2, 0xd4, 0xd0, !C),
        (0xda, 0xdc, 0xd8, C),
        (0xe2, 0xe4, 0xe0, !PV),
        (0xea, 0xec, 0xe8, PV),
        (0xf2, 0xf4, 0xf0, !S),
        (0xfa, 0xfc, 0xf8, S),
    ] {
        let code = [jp, 7, 0, call, 11, 0, ret, call, 11, 0, 0, ret];
        let mut bus = TestBus::new(0, &code);
        let mut cpu = Z80 {
            f: !flags,
            sp: 1,
            ..Z80::default()
        };
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.wz), (3, 7));
        cpu.step(&mut bus);
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.wz, cpu.sp, cpu.ticks), (7, 11, 1, 375));
        assert_eq!(
            bus.events,
            [
                Fetch(60, 0, jp),
                Fetch(105, 1, 7),
                Fetch(150, 2, 0),
                Fetch(210, 3, call),
                Fetch(255, 4, 11),
                Fetch(300, 5, 0),
                Fetch(360, 6, ret),
            ]
        );

        let mut bus = TestBus::new(0, &code);
        let mut cpu = Z80 {
            f: flags,
            sp: 1,
            ..Z80::default()
        };
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.wz), (7, 7));
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.wz, cpu.sp), (11, 11, 0xffff));
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.wz, cpu.sp, cpu.ticks), (10, 10, 1, 570));
        assert_eq!(
            bus.events,
            [
                Fetch(60, 0, jp),
                Fetch(105, 1, 7),
                Fetch(150, 2, 0),
                Fetch(210, 7, call),
                Fetch(255, 8, 11),
                Fetch(300, 9, 0),
                Write(360, 0, 0),
                Write(405, 0xffff, 10),
                Fetch(465, 11, ret),
                DataPhase(570),
                Read(525, 0xffff, 10),
                Read(570, 0, 0),
            ]
        );
    }
}

#[test]
fn djnz_and_jr_fetch_across_wrap_but_only_taken_branches_change_wz() {
    let mut cpu = Z80 {
        pc: 0xffff,
        bc: 0x0201,
        f: C,
        ..Z80::default()
    };
    let mut bus = TestBus::new(cpu.pc, &[0x10, 0xfe, 0x30, 0x7f, 0x38, 0x80]);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.bc), (0xffff, 0xffff, 0x0101));
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.bc), (3, 0xffff, 1));
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.f, cpu.ticks), (0xff85, 0xff85, C, 600));
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0xffff, 0x10),
            Fetch(120, 0, 0xfe),
            Fetch(255, 0xffff, 0x10),
            Fetch(315, 0, 0xfe),
            Fetch(375, 1, 0x30),
            Fetch(420, 2, 0x7f),
            Fetch(480, 3, 0x38),
            Fetch(525, 4, 0x80),
        ]
    );
}

#[test]
fn irq_after_ei_and_prefixed_ldir_returns_to_ed_not_the_index_chain() {
    let mut cpu = Z80 {
        pc: 0x32,
        bc: 2,
        hl: 0x32,
        de: 0x100,
        ..Z80::default()
    };
    let mut bus = TestBus::new(cpu.pc, &[0xfb, 0xdd, 0xfd, 0xed, 0xb0, 0x76, 0xed, 0x4d]);
    bus.irq = true;
    cpu.step(&mut bus); // EI
    cpu.step(&mut bus); // DD FD LDIR, first iteration
    assert_eq!((cpu.pc, cpu.wz, cpu.r, cpu.ticks), (0x35, 0x36, 4, 495));
    cpu.step(&mut bus); // IRQ
    assert_eq!((cpu.pc, cpu.r, cpu.ticks), (0x38, 4, 690));
    cpu.step(&mut bus); // RETI
    assert_eq!((cpu.pc, cpu.wz, cpu.sp), (0x35, 0x35, 0));
    cpu.step(&mut bus); // LDIR, final iteration
    assert_eq!((cpu.pc, cpu.bc, cpu.r, cpu.ticks), (0x37, 0, 8, 1140));
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0x32, 0xfb),
            Fetch(120, 0x33, 0xdd),
            Fetch(180, 0x34, 0xfd),
            Fetch(240, 0x35, 0xed),
            Fetch(300, 0x36, 0xb0),
            DataPhase(420),
            Read(345, 0x32, 0xfb),
            Write(390, 0x100, 0xfb),
            Write(645, 0xffff, 0),
            Write(690, 0xfffe, 0x35),
            Fetch(750, 0x38, 0xed),
            Fetch(810, 0x39, 0x4d),
            DataPhase(900),
            Read(855, 0xfffe, 0x35),
            Read(900, 0xffff, 0),
            Fetch(960, 0x35, 0xed),
            Fetch(1020, 0x36, 0xb0),
            DataPhase(1140),
            Read(1065, 0x33, 0xdd),
            Write(1110, 0x101, 0xdd),
        ]
    );
}

#[test]
fn nmi_preempts_ei_delay_and_retn_allows_irq_before_the_next_fetch() {
    let mut cpu = Z80 {
        pc: 0x64,
        sp: 0x8000,
        ..Z80::default()
    };
    let mut bus = TestBus::new(cpu.pc, &[0xfb, 0x76, 0xed, 0x45]);
    bus.irq = true;
    cpu.step(&mut bus); // EI
    cpu.nmi();
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.r, cpu.ticks), (0x66, 0x66, 1, 225));
    assert!(!cpu.iff1 && cpu.iff2);
    cpu.step(&mut bus); // RETN, not HALT
    assert_eq!((cpu.pc, cpu.sp, cpu.r), (0x65, 0x8000, 3));
    assert!(cpu.iff1 && !cpu.after_ei);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.r, cpu.ticks), (0x38, 0x38, 3, 630));
    assert!(!cpu.iff1 && !cpu.iff2 && !cpu.halted);
    assert_eq!(
        bus.events,
        [
            Fetch(60, 0x64, 0xfb),
            Write(180, 0x7fff, 0),
            Write(225, 0x7ffe, 0x65),
            Fetch(285, 0x66, 0xed),
            Fetch(345, 0x67, 0x45),
            DataPhase(435),
            Read(390, 0x7ffe, 0x65),
            Read(435, 0x7fff, 0),
            Write(585, 0x7fff, 0),
            Write(630, 0x7ffe, 0x65),
        ]
    );
}

#[test]
fn im2_reads_the_wrapping_vector_after_overlapping_stack_writes() {
    let mut cpu = Z80 {
        pc: 0x1234,
        sp: 1,
        i: 0xff,
        im: 2,
        iff1: true,
        ..Z80::default()
    };
    let mut bus = TestBus::new(cpu.pc, &[0x76]);
    bus.irq = true;
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.wz, cpu.sp), (0x1234, 0x1234, 0xffff));
    cpu.step(&mut bus);
    assert!(cpu.halted);
    assert_eq!(
        bus.events,
        [
            Write(150, 0, 0x12),
            Write(195, 0xffff, 0x34),
            DataPhase(285),
            Read(240, 0xffff, 0x34),
            Read(285, 0, 0x12),
            Fetch(345, 0x1234, 0x76),
        ]
    );
}

#[test]
fn ei_delays_irq_through_the_entire_prefixed_halt() {
    for im in 0..=2 {
        let mut cpu = Z80 {
            ticks: 0,
            im,
            i: 0xff,
            ..registers()
        };
        let mut bus = TestBus::new(cpu.pc, &[0xfb, 0xdd, 0xfd, 0x76]);
        bus.irq = true;
        cpu.step(&mut bus);
        cpu.step(&mut bus);
        assert!(cpu.halted);
        assert_eq!((cpu.pc, cpu.r, cpu.ticks), (0x456b, 0x81, 16 * 15));
        cpu.step(&mut bus);
        assert!(!cpu.halted && !cpu.iff1 && !cpu.iff2);
        assert_eq!(
            &bus.events[4..6],
            &[Write(390, 0xdffd, 0x45), Write(435, 0xdffc, 0x6b)]
        );
        if im == 2 {
            assert_eq!(
                &bus.events[6..],
                &[DataPhase(525), Read(480, 0xffff, 0xa5), Read(525, 0, 0xa5)]
            );
            assert_eq!((cpu.pc, cpu.ticks), (0xa5a5, 35 * 15));
        } else {
            assert_eq!((cpu.pc, cpu.ticks), (0x38, 29 * 15));
        }
    }
}

#[test]
fn block_repeats_refetch_only_ed_then_finish_or_stop_on_a_match() {
    // Memory repeats latch the opcode address. Port repeats retain BC +/- 1,
    // using the original B on input and the decremented B on output.
    for (op, repeat_wz) in [
        (0xb0, 0x4569),
        (0xb1, 0x4569),
        (0xb2, 0x0300),
        (0xb3, 0x0200),
        (0xb8, 0x4569),
        (0xb9, 0x4569),
        (0xba, 0x02fe),
        (0xbb, 0x01fe),
    ] {
        let mut cpu = Z80 {
            bc: if op & 2 == 0 { 2 } else { 0x02ff },
            hl: if op & 8 == 0 { 0xffff } else { 0 },
            ticks: 0,
            ..registers()
        };
        let code = [0xfd, 0xed, op];
        let mut bus = TestBus::new(cpu.pc, &code);
        let cost = if matches!(op, 0xb2 | 0xba) { 20 } else { 16 };
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.r, cpu.ticks), (0x4568, 0x81, (cost + 9) * 15));
        assert_eq!(cpu.wz, repeat_wz, "ED {op:02X}");
        if op & 2 == 0 {
            assert_eq!(bus.events[3], DataPhase(20 * 15));
        }
        let next = bus.events.len();
        let start = cpu.ticks;
        cpu.step(&mut bus);
        assert_eq!(
            &bus.events[next..next + 2],
            &[
                Fetch(start + 60, 0x4568, 0xed),
                Fetch(start + 120, 0x4569, op)
            ]
        );
        assert_eq!(
            (cpu.pc, cpu.r, cpu.ticks),
            (0x456a, 0x83, start + cost * 15)
        );
        assert_eq!(cpu.hl, if op & 8 == 0 { 1 } else { 0xfffe });
    }
    for op in [0xb1, 0xb9] {
        let mut cpu = Z80 {
            hl: 0x4000,
            pc: 0x4000,
            a: 0xed,
            ..registers()
        };
        let code = [0xed, op, 0x76];
        let mut bus = TestBus::new(cpu.pc, &code);
        cpu.step(&mut bus);
        assert_eq!((cpu.pc, cpu.bc, cpu.f & Z), (0x4002, 0x02bd, Z));
        cpu.step(&mut bus);
        assert!(cpu.halted);
    }
}
