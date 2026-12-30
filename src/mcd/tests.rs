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
fn a_timer_counts_the_time_that_it_was_late() {
    let mut console = console();
    let io = &mut console.bus.mcd.as_mut().unwrap().io;
    io.gate.set8(0x31, 1);
    io.gate.timer = 3000;
    let end = io.gate.clock + 3184;
    io.advance(end, end);
    assert_eq!(io.gate.timer, 2 * gate::TICK - 184);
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

/// A console that starts from a cartridge with a unit below it.
fn beside_cartridge(main: &[u16], bios: &[u8]) -> Genesis {
    cartridge_with(&[(0x200, main)], bios)
}

fn cartridge_with(program: &[(usize, &[u16])], bios: &[u8]) -> Genesis {
    let mut rom = vec![0; 0x20_0000];
    let start = [0x00ff, 0xfe00, 0, 0x200];
    for (at, words) in [(0, &start[..])].iter().chain(program) {
        for (bytes, word) in rom[*at..].as_chunks_mut::<2>().0.iter_mut().zip(*words) {
            *bytes = word.to_be_bytes();
        }
    }
    let mut console = Genesis::new(&rom, Region::America, false);
    console.attach_cd(bios, Disc::none());
    console
}

#[test]
fn a_cartridge_finds_the_unit_above_it() {
    let mut bios = vec![0; BIOS_BYTES];
    bios[0x300..0x302].copy_from_slice(&[0x12, 0x34]);
    let main = [
        0x13fc, 2, 0x00a1, 0x2001, // MOVE.B #2,$a12001: take the sub CPU's bus
        0x33fc, 0x5678, 0x0042, 0x0000, // MOVE.W #$5678,$420000
        0x33fc, 0x9abc, 0x0060, 0x0002, // MOVE.W #$9abc,$600002
        0x33f9, 0x0040, 0x0300, 0x00ff, 0, // MOVE.W $400300,$ff0000
        0x33f9, 0x0044, 0x0300, 0x00ff, 2, // MOVE.W $440300,$ff0002
        0x33f9, 0x0046, 0x0000, 0x00ff, 4, // MOVE.W $460000,$ff0004
        0x33f9, 0x0064, 0x0002, 0x00ff, 6, // MOVE.W $640002,$ff0006
        0x33f9, 0x0000, 0x0200, 0x00ff, 8, // MOVE.W $200,$ff0008
        0x60fe,
    ];
    let mut console = beside_cartridge(&main, &bios);
    run(&mut console, 1);

    let expected = [0x12, 0x34, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x13, 0xfc];
    assert_eq!(console.bus.ram[..10], expected);
    let unit = &console.bus.mcd.as_ref().unwrap().io;
    assert_eq!(unit.prg[..2], [0x56, 0x78]);
    assert_eq!(unit.word[2..4], [0x9a, 0xbc]);
}

/// Transfer three words from an address to video RAM and read them back.
fn transferred(from: u32) -> [u8; 6] {
    let half = from >> 1;
    let register = |number: u16, value: u32| 0x8000 | number << 8 | (value & 0xff) as u16;
    let mut main = vec![
        0x33fc, 0x1111, 0x0060, 0x0000, // MOVE.W #$1111,$600000
        0x33fc, 0x2222, 0x0060, 0x0002, // MOVE.W #$2222,$600002
        0x4bf9, 0x00c0, 0x0004, // LEA $c00004,A5
    ];
    for value in [
        register(1, 0x14),
        register(15, 2),
        register(19, 3),
        register(20, 0),
        register(21, half),
        register(22, half >> 8),
        register(23, half >> 16),
        0x4000,
        0x0080,
        0,
        0,
    ] {
        main.extend([0x3abc, value]); // MOVE.W #value,(A5)
    }
    for at in [0, 2, 4] {
        main.extend([0x33f9, 0x00c0, 0, 0x00ff, at]); // MOVE.W $c00000,$ff0000+at
    }
    main.push(0x60fe);
    let mut console = beside_cartridge(&main, &vec![0; BIOS_BYTES]);
    run(&mut console, 2);
    console.bus.ram[..6].try_into().unwrap()
}

#[test]
fn only_transfers_from_the_units_word_ram_arrive_late() {
    let program = [0x33, 0xfc, 0x11, 0x11, 0x00, 0x60];
    assert_eq!(transferred(0x200), program);
    // The first word is whatever was on the bus.
    assert_eq!(transferred(0x600000)[2..], [0x11, 0x11, 0x22, 0x22]);
}

#[test]
fn a_unit_below_a_cartridge_has_no_backup_cartridge() {
    let console = beside_cartridge(&[0x60fe], &vec![0; BIOS_BYTES]);
    assert_eq!(console.save_sizes()[1], 0x2000);
}

#[test]
fn a_snapshot_of_a_cartridge_and_a_unit_continues_exactly() {
    // The sub CPU's program goes to $420000.
    let mut main = MAIN;
    main[8] = 0x0042;
    let program: [(usize, &[u16]); 3] = [(0x200, &main), (0x300, &[1, 0, 0, 0x40]), (0x340, &SUB)];
    let start = || cartridge_with(&program, &vec![0; BIOS_BYTES]);
    let mut console = start();
    run(&mut console, 5);
    assert!(exchanges(&console) > 1000, "{}", exchanges(&console));
    let state = snapshot(&console);
    let mut other = start();
    other.restore(Reader::new(&state)).unwrap();
    assert!(run(&mut other, 2) == run(&mut console, 2));
    assert!(snapshot(&other) == snapshot(&console));
}

#[test]
fn a_byte_of_the_stopwatch_moves() {
    let main = [
        0x13f9, 0x00a1, 0x200d, 0x00ff, 0, // MOVE.B $a1200d,$ff0000
        0x303c, 0x0100, // MOVE.W #$100,D0
        0x51c8, 0xfffe, // DBRA D0,self
        0x13f9, 0x00a1, 0x200d, 0x00ff, 1, // MOVE.B $a1200d,$ff0001
        0x60fe,
    ];
    let mut console = build(&main, &[]);
    run(&mut console, 1);
    assert_ne!(console.bus.ram[0], console.bus.ram[1]);
}

#[test]
fn a_unit_covers_the_top_of_a_large_cartridge() {
    let mut rom = vec![0x77; 0x60_0000];
    rom[..512].fill(0);
    let mut console = Genesis::new(&rom, Region::America, false);
    assert_eq!(console.bus.data_word(0x40_0300), 0x7777);
    console.attach_cd(&vec![0x22; BIOS_BYTES], Disc::none());
    assert_eq!(console.bus.data_word(0x3f_fffe), 0x7777);
    assert_eq!(console.bus.data_word(0x40_0300), 0x2222);
    assert_eq!(console.bus.read_byte(0, 0x40_0300, 0), 0x22);
}

#[test]
fn a_unit_keeps_running_when_its_cartridge_restarts() {
    // Only start the sub CPU if it isn't running.
    let mut main = vec![0x0839, 0, 0x00a1, 0x2001, 0x6650]; // BTST #0,$a12001; BNE
    main.extend(MAIN);
    main[5 + 8] = 0x0042;
    main.extend([0x33fc, 1, 0x00ff, 2, 0x60fe]); // MOVE.W #1,$ff0002; BRA self
    let count = [0x5278, 0x1000, 0x60fa]; // ADDQ.W #1,$1000; BRA
    let program: [(usize, &[u16]); 3] =
        [(0x200, &main), (0x300, &[1, 0, 0, 0x40]), (0x340, &count)];
    let mut console = cartridge_with(&program, &vec![0; BIOS_BYTES]);
    let counted = |console: &Genesis| {
        let prg = &console.bus.mcd.as_ref().unwrap().io.prg;
        u16::from_be_bytes([prg[0x1000], prg[0x1001]])
    };
    run(&mut console, 1);
    let before = counted(&console);
    assert!(before > 0);
    assert_eq!(console.bus.ram[3], 0);

    console.reset();
    run(&mut console, 1);

    assert_eq!(console.bus.ram[3], 1, "the cartridge starts again");
    assert!(counted(&console) > before);
}
