//! Original Rust differential tests, not copied from upstream. Behavior reference:
//! Genesis Plus GX core/z80/z80.c at 51348f65738b0c75f4b8b4488fbc67645e3769af,
//! Juergen Buchmueller (Portable Z80), Eke-Eke (GX changes). See ../../z80.rs
//! for the non-commercial freeware notice and GX license terms.

use crate::z80::*;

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
    writes: Vec<(u16, u8)>,
    events: Vec<Event>,
    irq: bool,
    stock_decodes: usize,
}

impl<'a> TestBus<'a> {
    fn new(origin: u16, code: &'a [u8]) -> Self {
        Self {
            origin,
            code,
            writes: vec![],
            events: vec![],
            irq: false,
            stock_decodes: 0,
        }
    }

    // A sparse overlay keeps writes visible across steps without copying 64 KiB per opcode.
    fn memory(&self, addr: u16) -> u8 {
        if let Some(&(_, value)) = self.writes.iter().rev().find(|&&(a, _)| a == addr) {
            return value;
        }
        let [hi, lo] = addr.to_be_bytes();
        self.code
            .get(usize::from(addr.wrapping_sub(self.origin)))
            .copied()
            .unwrap_or(hi.rotate_left(3) ^ lo ^ 0xa5)
    }
}

impl Bus for TestBus<'_> {
    fn stock_decode(&mut self) {
        self.stock_decodes += 1;
    }

    fn data_phase(&mut self, at: u64) {
        self.events.push(Event::DataPhase(at));
    }

    fn fetch(&mut self, at: u64, addr: u16) -> u8 {
        let value = self.memory(addr);
        self.events.push(Event::Fetch(at, addr, value));
        value
    }

    fn read(&mut self, at: u64, addr: u16) -> u8 {
        let value = self.memory(addr);
        self.events.push(Event::Read(at, addr, value));
        value
    }

    fn write(&mut self, at: u64, addr: u16, value: u8) {
        self.events.push(Event::Write(at, addr, value));
        self.writes.push((addr, value));
    }

    fn input(&mut self, at: u64, port: u16) -> u8 {
        let [hi, lo] = port.to_be_bytes();
        let value = hi ^ lo.rotate_right(1) ^ 0x81;
        self.events.push(Event::Input(at, port, value));
        value
    }

    fn output(&mut self, at: u64, port: u16, value: u8) {
        self.events.push(Event::Output(at, port, value));
    }

    fn irq(&self) -> bool {
        self.irq
    }
}

// Each step specifies the IRQ line and the expected number of terminal dispatches.
// HALT refreshes, interrupt entry and a prefix-only address space have none.
fn compare(initial: &Z80, code: &[u8], steps: &[(bool, usize)]) {
    let mut stock = initial.clone();
    let mut toolkit = initial.clone();
    let mut reference = TestBus::new(initial.pc, code);
    let mut actual = TestBus::new(initial.pc, code);
    for (step, &(irq, decodes)) in steps.iter().enumerate() {
        for bus in [&mut reference, &mut actual] {
            bus.events.clear();
            bus.stock_decodes = 0;
            bus.irq = irq;
        }
        stock.step_with::<false>(&mut reference);
        toolkit.step(&mut actual);
        assert_eq!(
            (reference.stock_decodes, actual.stock_decodes),
            (decodes, 0),
            "(stock, toolkit) handwritten dispatches for {code:02x?}, step {step}, {initial:?}"
        );
        assert_eq!(
            actual.events, reference.events,
            "{code:02x?}, step {step}, {initial:?}"
        );
        assert_eq!(toolkit, stock, "{code:02x?}, step {step}, {initial:?}");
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

#[test]
fn every_byte_in_all_seven_opcode_spaces() {
    // Vary condition bits independently enough to distinguish all eight conditions,
    // take both DJNZ paths, and cross the PC, SP, refresh and tick boundaries.
    for (cpu, d) in [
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
            // The suffix also terminates prefixes encountered in the swept slot.
            for prefix in [
                &[][..],
                &[0xcb],
                &[0xed],
                &[0xdd],
                &[0xfd],
                &[0xdd, 0xcb, d],
                &[0xfd, 0xcb, d],
            ] {
                let mut code = [0; 7];
                code[..prefix.len()].copy_from_slice(prefix);
                code[prefix.len()..prefix.len() + 4].copy_from_slice(&[op, d, 0xff, 0x35]);
                compare(&cpu, &code[..prefix.len() + 4], &[(false, 1)]);
            }
        }
    }
}

#[test]
fn mixed_prefixes_select_the_last_index_or_yield_to_ed() {
    for code in [
        &[0xdd, 0xfd, 0xfd, 0x66, 0x7f][..],
        &[0xfd, 0xdd, 0x75, 0x80],
        &[0xdd, 0xfd, 0xdd, 0xcb, 0xfd, 0x04],
        &[0xfd, 0xdd, 0xfd, 0xcb, 0x02, 0x7d],
        &[0xdd, 0xfd, 0xed, 0x63, 0xff, 0xff],
        &[0xfd, 0xdd, 0xed, 0x5f],
    ] {
        compare(&registers(), code, &[(false, 1)]);
    }
    compare(&registers(), &vec![0xdd; 65536], &[(false, 0)]);
}

#[test]
fn indexed_store_overwrites_the_next_opcode_across_pc_wrap() {
    let cpu = Z80 {
        pc: 0xfffc,
        ix: 1,
        ..registers()
    };
    // LD (IX-1),76 turns the NOP at 0000 into HALT.
    compare(
        &cpu,
        &[0xdd, 0x36, 0xff, 0x76, 0x00],
        &[(false, 1), (false, 1), (false, 0)],
    );
}

#[test]
fn block_repeats_refetch_ed_then_finish_or_stop_on_a_match() {
    for op in [0xb0, 0xb1, 0xb2, 0xb3, 0xb8, 0xb9, 0xba, 0xbb] {
        let cpu = Z80 {
            bc: if op & 2 == 0 { 2 } else { 0x02ff },
            hl: if op & 8 == 0 { 0xffff } else { 0 },
            ..registers()
        };
        compare(&cpu, &[0xfd, 0xed, op], &[(false, 1), (false, 1)]);
    }
    for op in [0xb1, 0xb9] {
        // Compare against the ED byte itself, with BC still nonzero after the match.
        let cpu = Z80 {
            hl: 0x4000,
            pc: 0x4000,
            a: 0xed,
            ..registers()
        };
        compare(
            &cpu,
            &[0xed, op, 0x76],
            &[(false, 1), (false, 1), (false, 0)],
        );
    }
}

#[test]
fn interrupt_boundaries_and_halt_refresh() {
    for im in 0..=2 {
        let cpu = Z80 {
            im,
            i: 0xff,
            ..registers()
        };
        // EI delays the pending IRQ through HALT. IM2 reads across FFFF:0000.
        compare(&cpu, &[0xfb, 0x76], &[(true, 1), (true, 1), (true, 0)]);
    }
    let cpu = Z80 {
        iff1: true,
        ..registers()
    };
    compare(&cpu, &[0x76], &[(false, 1), (false, 0), (true, 0)]);
    compare(&cpu, &[0xed, 0xb0], &[(false, 1), (true, 0)]);

    // NMI wins over IRQ, RETN restores IFF1, then IRQ can enter.
    let cpu = Z80 {
        pc: 0x64,
        pending_nmi: true,
        halted: true,
        ..cpu
    };
    compare(
        &cpu,
        &[0, 0, 0xed, 0x45],
        &[(true, 0), (true, 1), (true, 0)],
    );
}
