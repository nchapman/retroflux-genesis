//! Both CPUs running a made-up BIOS, with no disc data.
use super::*;
use crate::genesis::Genesis;

/// The main CPU loads the sub CPU's program and starts it.
const MAIN: [u16; 40] = [
    0x33fc, 0x0002, 0x00a1, 0x2000, // MOVE.W #2,$a12000: take program RAM
    0x41f9, 0x0000, 0x0300, // LEA $300,A0
    0x43f9, 0x0002, 0x0000, // LEA $20000,A1
    0x303c, 0x007f, // MOVE.W #127,D0
    0x32d8, // MOVE.W (A0)+,(A1)+
    0x51c8, 0xfffc, // DBF D0
    0x13fc, 0x0001, 0x00a1, 0x2001, // MOVE.B #1,$a12001: run
    // Send a count, wait for it to come back, and tally the exchange.
    0x5241, // ADDQ.W #1,D1
    0x33c1, 0x00a1, 0x2010, // MOVE.W D1,$a12010
    0x3439, 0x00a1, 0x2020, // MOVE.W $a12020,D2
    0xb441, // CMP.W D1,D2
    0x66f6, // BNE
    0x5279, 0x00ff, 0x0000, // ADDQ.W #1,$ff0000
    0x60e6, // BRA
    0, 0, 0, 0, 0, 0, 0, 0,
];

/// The sub CPU returns each new count that it gets.
const SUB: [u16; 8] = [
    0x3038, 0x8010, // MOVE.W $ff8010,D0
    0xb240, // CMP.W D0,D1
    0x67f8, // BEQ
    0x3200, // MOVE.W D0,D1
    0x31c0, 0x8020, // MOVE.W D0,$ff8020
    0x60f0, // BRA
];

/// How a test controls and counts parking.
#[derive(Default)]
pub(super) struct Parking {
    pub forbidden: bool,
    pub times: u32,
}

/// The main CPU interrupts the sub CPU at varying times.
const NUDGE: [u16; 19] = [
    0x3039, 0x00a1, 0x2020, // MOVE.W $a12020,D0
    0x0240, 0x01ff, // ANDI.W #$1ff,D0
    0x51c8, 0xfffe, // DBF D0,*
    0x13fc, 0x0001, 0x00a1, 0x2000, // MOVE.B #1,$a12000
    0x33f9, 0x00a1, 0x2020, 0x00ff, 0x0000, // MOVE.W $a12020,$ff0000
    0x5241, // ADDQ.W #1,D1
    0x60dc, // BRA
    0,
];

/// The sub CPU polls a flag in its own memory from subroutines. Its
/// interrupts, from the main CPU and the timer, set the flag.
const WAIT: [u16; 32] = [
    0x31fc, 0x000c, 0x8032, // MOVE.W #12,$ff8032: enable levels 2 and 3
    0x31fc, 0x0025, 0x8030, // MOVE.W #37,$ff8030: start the timer
    0x46fc, 0x2000, // MOVE #$2000,SR
    0x6118, // BSR nothing
    0x6118, // BSR poll
    0x67fa, // BEQ
    0x4238, 0x0300, // CLR.B $300
    0x5678, 0x0302, // ADDQ.W #3,$302
    0x31f8, 0x0302, 0x8020, // MOVE.W $302,$ff8020
    0x60ea, // BRA
    0, 0,      //
    0x4e75, // nothing: RTS
    0x4a38, 0x0300, // poll: TST.B $300
    0x4e75, // RTS
    0x50f8, 0x0300, // interrupt: ST $300
    0x4e73, // RTE
    0, 0, 0, 0,
];

fn console() -> Genesis {
    build(&MAIN, &[(0, &[1, 0, 0, 0x40]), (0x40, &SUB)])
}

/// A console with a program for each CPU, the sub CPU's in pieces.
fn build(main: &[u16], sub: &[(usize, &[u16])]) -> Genesis {
    let mut bios = vec![0; BIOS_BYTES];
    let mut put = |at: usize, words: &[u16]| {
        for (bytes, word) in bios[at..].as_chunks_mut::<2>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    };
    put(0, &[0x00ff, 0xfe00, 0, 0x200]);
    put(0x200, main);
    for (at, words) in sub {
        put(0x300 + at, words);
    }
    Genesis::sega_cd(&bios, Disc::blank(), Region::America, false)
}

fn exchanges(console: &Genesis) -> u16 {
    u16::from_be_bytes([console.bus.ram[0], console.bus.ram[1]])
}

fn snapshot(console: &Genesis) -> Vec<u8> {
    let mut bytes = vec![0; console.state_bytes()];
    let mut writer = Writer::new(&mut bytes);
    console.encode(&mut writer).unwrap();
    writer.finish().unwrap();
    bytes
}

fn run(console: &mut Genesis, frames: u32) -> Vec<[i16; 2]> {
    let mut audio = Vec::new();
    for _ in 0..frames {
        console.frame([0; 4], &mut audio);
    }
    audio
}

#[test]
fn the_cpus_answer_each_other() {
    let mut console = console();
    run(&mut console, 5);
    let before = exchanges(&console);
    run(&mut console, 1);
    let rate = exchanges(&console) - before;
    // An exchange takes both loops about 200 main CPU cycles.
    assert!((400..1200).contains(&rate), "{rate} exchanges in a frame");
}

#[test]
fn a_snapshot_continues_exactly() {
    let mut console = console();
    run(&mut console, 5);
    let state = snapshot(&console);
    let audio = run(&mut console, 3);

    let mut other = self::console();
    other.restore(Reader::new(&state)).unwrap();
    assert!(snapshot(&other) == state);
    assert!(run(&mut other, 3) == audio);
    assert!(snapshot(&other) == snapshot(&console));
}

#[test]
fn a_snapshot_at_another_time_is_refused() {
    let mut console = console();
    run(&mut console, 2);
    let mcd = console.bus.mcd.as_ref().unwrap();
    let mut state = vec![0; Mcd::SIZE];
    mcd.encode(&mut Writer::new(&mut state)).unwrap();
    let frame = |n: u64| mcd.decode(&mut Reader::new(&state), n * 262 * crate::timing::LINE);
    assert!(frame(2).is_ok());
    assert!(frame(1).is_err());
    assert!(frame(3).is_err());
}

#[test]
fn impossible_clocks_are_refused() {
    fn refused(deadline: u64, change: fn(&mut Io)) -> bool {
        let mut console = console();
        run(&mut console, 2);
        let mcd = console.bus.mcd.as_mut().unwrap();
        change(&mut mcd.io);
        let mut state = vec![0; Mcd::SIZE];
        mcd.encode(&mut Writer::new(&mut state)).unwrap();
        mcd.decode(&mut Reader::new(&state), deadline).is_err()
    }
    let now = 2 * 262 * crate::timing::LINE;
    assert!(!refused(now, |_| ()));
    assert!(refused(u64::MAX / 2, |_| ()));
    assert!(refused(now, |io| io.gate.timer = u64::MAX));
    assert!(refused(now, |io| io.gate.stopwatch = u64::MAX));
    assert!(refused(now, |io| io.cdc.moved = u64::MAX));
    assert!(refused(now, |io| io.cdc.decoded = u64::MAX));
    assert!(refused(now, |io| io.gfx.at = u64::MAX));
}

#[test]
fn each_region_reports_its_own_kind_of_console() {
    // Overseas is bit 7 and PAL bit 6. The European BIOS stops without both.
    let bits = [Region::Japan, Region::America, Region::Europe].map(|r| r.version() >> 6);
    assert_eq!(bits, [0b00, 0b10, 0b11]);
}

/// Compare a console that skips waits with one that never does. Returns the
/// first, and how often its sub CPU parked.
fn skips_exactly(
    main: &[u16],
    sub: &[(usize, &[u16])],
    each_frame: impl Fn(&mut Io),
) -> (Genesis, u32) {
    let main = [&MAIN[..19], main].concat();
    let [mut skips, mut steps] = [(); 2].map(|()| build(&main, sub));
    steps.bus.mcd.as_mut().unwrap().io.parking.forbidden = true;
    for frame in 0..60 {
        each_frame(&mut skips.bus.mcd.as_mut().unwrap().io);
        each_frame(&mut steps.bus.mcd.as_mut().unwrap().io);
        assert!(run(&mut skips, 1) == run(&mut steps, 1), "frame {frame}");
        assert!(snapshot(&skips) == snapshot(&steps), "frame {frame}");
    }
    let times = skips.bus.mcd.as_ref().unwrap().io.parking.times;
    (skips, times)
}

#[test]
fn a_parked_cpu_misses_nothing() {
    let handler = [0, 0xb2, 0, 0xb2];
    let sub: [(usize, &[u16]); 3] = [(0, &[1, 0, 0, 0x80]), (0x68, &handler), (0x80, &WAIT)];
    let (console, times) = skips_exactly(&NUDGE, &sub, |_| ());

    // Both kinds of interrupt were answered.
    assert!(exchanges(&console) > 1000, "{}", exchanges(&console));
    if cfg!(not(feature = "diagnostics")) {
        assert!(times > 100, "parked {times} times");
    }
}

/// Run a sub CPU loop that lets interrupts in only at one point.
fn unmasks_exactly(main: &[u16], enable: u16, body: &[u16], each_frame: impl Fn(&mut Io)) {
    let start = [
        0x31fc, enable, 0x8032, // MOVE.W #enable,$ff8032
        0x31fc, 0x0025, 0x8030, // MOVE.W #37,$ff8030: start the timer
    ];
    let back = 0x6000 | (0x100 - 2 * (body.len() as u16 + 1));
    let code = [&start, body, &[back]].concat();
    let handler = [0, 0xc0].repeat(5);
    let sub: [(usize, &[u16]); 4] = [
        (0, &[1, 0, 0, 0x80]),
        (0x68, &handler),
        (0x80, &code),
        (0xc0, &[0x50f8, 0x0300, 0x4e73]), // ST $300; RTE
    ];
    skips_exactly(main, &sub, each_frame);
}

/// MOVE #$2000,SR; TST.B $300; MOVE #$2700,SR
const UNMASK: [u16; 6] = [0x46fc, 0x2000, 0x4a38, 0x0300, 0x46fc, 0x2700];

#[test]
fn a_parked_cpu_unmasks_a_timer_interrupt_on_time() {
    unmasks_exactly(&[0x60fe], 1 << 3, &UNMASK, |_| ());
}

#[test]
fn a_pass_with_an_interrupt_is_not_a_wait() {
    // MOVE #$2000,SR; MOVE #$2700,SR; NOP...
    let body = [
        0x46fc, 0x2000, 0x46fc, 0x2700, 0x4e71, 0x4e71, 0x4e71, 0x4e71,
    ];
    unmasks_exactly(&[0x60fe], 1 << 3, &body, |_| ());
}

#[test]
fn a_parked_cpu_unmasks_a_transfer_interrupt_on_time() {
    // MOVE.W $a12008,D0; BRA
    let main = [0x3039, 0x00a1, 0x2008, 0x60f8];
    unmasks_exactly(&main, 1 << 5, &UNMASK, |io| io.send_to_main(2000));
}
