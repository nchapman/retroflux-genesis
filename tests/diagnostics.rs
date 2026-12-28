#![cfg(feature = "diagnostics")]
mod support;

use native_retroflux_genesis::{
    Core,
    diagnostics::{Action, Address, Owner, Trace, Value},
};
use retroflux_core::{Host, Session};
use retroflux_sdk::{Content, Location};
use retroflux_test_host::TestHost;
use retroflux_trace::watch::Watch;

fn host(sinks: &mut TestHost<Core>) -> Host<'_> {
    Host {
        input: &mut sinks.input,
        video: &mut sinks.video,
        audio: &mut sinks.audio,
        av: &mut sinks.av,
    }
}

fn sms(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 65536];
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0x7fff] = 0x40;
    rom[..code.len()].copy_from_slice(code);
    rom
}

fn genesis(code: &[u16]) -> Vec<u8> {
    let mut rom = vec![0; 512];
    rom[4..8].copy_from_slice(&512u32.to_be_bytes());
    rom[256..260].copy_from_slice(b"SEGA");
    rom.extend(code.iter().copied().flat_map(u16::to_be_bytes));
    rom
}

fn observe(rom: &[u8], offset: u64) -> Watch {
    let mut session = support::session::<Core>(Content::Bytes(rom), &[]).unwrap();
    let mut sinks = TestHost::<Core>::load(Content::None).unwrap();
    let mut watch = Watch::new(Location {
        region: "system",
        offset,
    });
    session
        .step_observed(&mut host(&mut sinks), &mut watch)
        .unwrap();
    watch
}

#[test]
fn sms_mirrors_share_history_but_remapped_saves_do_not() {
    let rom = sms(&[
        0x3e, 42, 0x32, 5, 0xc0, 0x32, 5, 0xe0, // write through both mirrors
        0x3e, 16, 0x32, 0xfc, 0xff, // map SRAM over the upper window
        0x32, 5, 0xc0, 0x76, // write SRAM, then halt
    ]);
    let watch = observe(&rom, 5);
    let last = watch.last_store().unwrap();
    assert_eq!(
        (
            last.frame,
            last.index,
            last.pc,
            last.address,
            last.before,
            last.after
        ),
        (1, 2, Some(5), 0xe005, 42, 42)
    );
    assert_eq!(watch.last_change().unwrap().pc, Some(2));
    assert!(observe(&rom, 0x1ffc).last_store().is_none());
}

#[test]
fn genesis_word_commits_each_lane_at_its_original_address() {
    let rom = genesis(&[0x33fc, 0xabcd, 0xe1, 4, 0x13fc, 0xcd, 0xff, 5, 0x60fe]);
    let high = observe(&rom, 4).last_store().unwrap();
    assert_eq!(
        (high.address, high.pc, high.after),
        (0xe10004, Some(512), 0xab)
    );
    let watch = observe(&rom, 5);
    assert_eq!(watch.last_change().unwrap().address, 0xe10005);
    let low = watch.last_store().unwrap();
    assert_eq!(
        (low.index, low.address, low.pc, low.before, low.after),
        (2, 0xff0005, Some(520), 0xcd, 0xcd)
    );
}

#[test]
fn impossible_capture_size_does_not_panic() {
    assert!(Trace::new(usize::MAX).is_err());
}

fn trace(rom: &[u8], limit: usize) -> Trace {
    let mut session = support::session::<Core>(Content::Bytes(rom), &[]).unwrap();
    let mut sinks = TestHost::<Core>::load(Content::None).unwrap();
    let mut trace = Trace::new(limit).unwrap();
    session
        .step_observed(&mut host(&mut sinks), &mut trace)
        .unwrap();
    trace
}

fn banked_guest() -> Vec<u8> {
    let mut code = vec![0x33fc, 0x100, 0xa1, 0x1100, 0x33fc, 0x100, 0xa1, 0x1200]; // BUSREQ, release reset
    let sound = [
        0x3e, 1, 0x32, 0, 0x60, 0x32, 0, 0x60, 0x32, 0, 0x60, // bank $e00000
        0x3e, 0x55, 0x32, 5, 0x80, 0x3a, 5, 0x80, 0x76, // store, read back, halt
    ];
    for (i, byte) in sound.into_iter().enumerate() {
        code.extend([0x13fc, byte, 0xa0, 0x2000 + i as u16]); // upload through ZRAM mirror
    }
    code.extend([0x33fc, 0, 0xa1, 0x1100, 0x4e72, 0x2700]); // release bus; STOP
    genesis(&code)
}

#[test]
fn banked_access_keeps_z80_identity_and_resolved_main_address() {
    let rom = banked_guest();
    let watch = observe(&rom, 5);
    let last = watch.last_store().unwrap();
    assert_eq!(
        (last.index, last.address, last.pc, last.after),
        (1, 0x8005, Some(13), 0x55)
    );
    let capture = trace(&rom, 512);
    let events = capture.events();
    let address = Address {
        logical: 0x8005,
        main: Some(0xe00005),
        physical: Location {
            region: "system",
            offset: 5,
        },
    };
    let index = events
        .iter()
        .position(|e| e.action == Action::Write(address, Value::Byte(0x55)))
        .unwrap();
    let store = events[index + 2];
    assert_eq!(
        (store.owner, store.pc, store.action),
        (Owner::Z80, Some(13), Action::Store(address, 0, 0x55))
    );
    assert_eq!(events[index + 1].action, Action::Stall(45));
    assert_eq!(store.ticks, events[index].ticks + 45);
    // The Z80 can write work RAM, but its reads there float high.
    assert!(
        events
            .iter()
            .any(|e| e.pc == Some(16) && e.action == Action::Read(address, Value::Byte(0xff)))
    );
    let mirror = Address {
        logical: 0xa02000,
        main: Some(0xa02000),
        physical: Location {
            region: "zram",
            offset: 0,
        },
    };
    assert!(
        events
            .iter()
            .any(|e| e.action == Action::Store(mirror, 0, 0x3e))
    );
}

#[test]
fn word_attempt_is_not_an_extra_pair_of_byte_writes() {
    let rom = genesis(&[
        0x33fc, 0xabcd, 0xe1, 4, 0x33fc, 0x1234, 0, 4, 0x4e72, 0x2700,
    ]);
    let capture = trace(&rom, 128);
    let writes: Vec<_> = capture
        .events()
        .iter()
        .filter_map(|e| match e.action {
            Action::Write(a, v) => Some((e.pc, a.logical, v)),
            _ => None,
        })
        .collect();
    assert_eq!(
        writes,
        [
            (Some(512), 0xe10004, Value::Word(0xabcd)),
            (Some(520), 4, Value::Word(0x1234))
        ]
    );
    let stores: Vec<_> = capture
        .events()
        .iter()
        .filter_map(|e| match e.action {
            Action::Store(a, _, v) => Some((a.physical.offset, v)),
            _ => None,
        })
        .collect();
    assert_eq!(stores, [(4, 0xab), (5, 0xcd)]);
}

#[test]
fn gear_trace_captures_page_at_access_and_both_status_irq_edges() {
    let mut rom = sms(&[
        0x3e, 3, 0x32, 0xfe, 0xff, 0x3a, 5, 0x40, // select page 3 and read it
        0x3e, 1, 0x32, 0xfe, 0xff, // remap
        0x3e, 0x20, 0xd3, 0xbf, 0x3e, 0x81, 0xd3, 0xbf, // enable pending VINT
        0xdb, 0xbf, 0x76, // acknowledge via status
    ]);
    rom[0x7fff] = 0x60;
    rom[0xc005] = 0xa5;
    let capture = trace(&rom, 64);
    let page = Address {
        logical: 0x4005,
        main: None,
        physical: Location {
            region: "rom",
            offset: 0xc005,
        },
    };
    assert!(
        capture
            .events()
            .iter()
            .any(|e| e.action == Action::Read(page, Value::Byte(0xa5)))
    );
    let edges: Vec<_> = capture
        .events()
        .iter()
        .filter_map(|e| match e.action {
            Action::Irq(a, b) => Some((a, b)),
            _ => None,
        })
        .collect();
    assert_eq!(edges, [(0, 1), (1, 0)]);
    assert_eq!(capture.events().len(), 64);
    assert!(capture.dropped() > 0);
}

#[test]
fn observers_preserve_outputs_storage_and_continuation() {
    for rom in [
        sms(&[
            0xdb, 0xbf, 0x32, 5, 0xc0, 0x3e, 8, 0x32, 0xfc, 0xff, 0x32, 5, 0x80, 0x18, 0xf1,
        ]),
        banked_guest(),
    ] {
        let mut plain = support::host::<Core>(Content::Bytes(&rom)).unwrap();
        let mut session = support::session::<Core>(Content::Bytes(&rom), &[]).unwrap();
        let mut sinks = TestHost::<Core>::load(Content::None).unwrap();
        let mut state = vec![0; session.state_bytes()];
        let mut watch = Watch::new(Location {
            region: "system",
            offset: 5,
        });
        let mut trace = Trace::new(8).unwrap();
        for step in 0..3 {
            let mut h = host(&mut sinks);
            match step {
                0 => session.step_observed(&mut h, &mut watch),
                1 => session.step_observed(&mut h, &mut trace),
                _ => session.step(&mut h),
            }
            .unwrap();
            plain.run_frames(1).unwrap();
            session.serialize(&mut state).unwrap();
            assert!(state == plain.capture_state().unwrap());
            assert_eq!(session.system_ram(), plain.session().system_ram());
            assert_eq!(session.battery(), plain.session().battery());
            assert_eq!(sinks.video.last_frame(), plain.video.last_frame());
            assert_eq!(sinks.audio.samples(), plain.audio.samples());
            assert_eq!(sinks.av.changes(), plain.av.changes());
        }
        assert!(trace.dropped() > 0);
        trace.clear();
        assert!(trace.events().is_empty());
        assert_eq!(trace.dropped(), 0);
    }
}

#[test]
fn invalid_watch_is_rejected_before_collecting_evidence() {
    for target in [
        Location {
            region: "display",
            offset: 0,
        },
        Location {
            region: "system",
            offset: 8192,
        },
    ] {
        let mut session = support::session::<Core>(Content::Bytes(&sms(&[0x76])), &[]).unwrap();
        let mut sinks = TestHost::<Core>::load(Content::None).unwrap();
        let mut watch = Watch::new(target);
        assert!(
            session
                .step_observed(&mut host(&mut sinks), &mut watch)
                .is_err()
        );
        assert_eq!(watch, Watch::new(target));
        assert_eq!(sinks.video.presentations(), 0);
    }
}

#[test]
fn dma_source_and_wait_are_not_cpu_reads() {
    let mut code = vec![0x33fc, 0x1234, 0xff, 0];
    // Two words from $fe0000 (work RAM mirror) to VRAM.
    for value in [0x8004, 0x8154, 0x8f02, 0x9302, 0x977f, 0x4000, 0x0080] {
        code.extend([0x33fc, value, 0xc0, 4]);
    }
    code.extend([0x4e72, 0x2700]);
    let capture = trace(&genesis(&code), 128);
    let mut dma = capture.events().iter().filter(|e| e.owner == Owner::VdpDma);
    let first = dma.next().unwrap();
    let address = Address {
        logical: 0xfe0000,
        main: Some(0xfe0000),
        physical: Location {
            region: "system",
            offset: 0,
        },
    };
    assert_eq!(first.pc, None);
    assert_eq!(first.action, Action::Read(address, Value::Word(0x1234)));
    assert_eq!(dma.count(), 1);
    assert!(
        capture
            .events()
            .iter()
            .any(|e| e.owner == Owner::M68k && matches!(e.action, Action::Stall(15..)))
    );
}

#[test]
fn genesis_interrupts_report_changes_not_repeated_samples() {
    // Enable VINT, then STOP with interrupts masked so the line stays high.
    let rom = genesis(&[0x33fc, 0x8120, 0xc0, 4, 0x4e72, 0x2700]);
    let mut session = support::session::<Core>(Content::Bytes(&rom), &[]).unwrap();
    let mut sinks = TestHost::<Core>::load(Content::None).unwrap();
    let mut capture = Trace::new(16).unwrap();
    session.step(&mut host(&mut sinks)).unwrap();
    session
        .step_observed(&mut host(&mut sinks), &mut capture)
        .unwrap();
    let start = 262 * 3420;
    let edges: Vec<_> = capture
        .events()
        .iter()
        .map(|e| (e.owner, e.ticks, e.action))
        .collect();
    assert_eq!(
        edges,
        [
            (Owner::M68k, start + 770, Action::Irq(0, 6)),
            (Owner::Z80, start + 770, Action::Irq(0, 1)),
            (Owner::Z80, start + 3420, Action::Irq(1, 0)),
        ]
    );
}
