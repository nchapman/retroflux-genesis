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

fn console() -> Genesis {
    let mut bios = vec![0; BIOS_BYTES];
    let mut put = |at: usize, words: &[u16]| {
        for (bytes, word) in bios[at..].as_chunks_mut::<2>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    };
    put(0, &[0x00ff, 0xfe00, 0, 0x200]);
    put(0x200, &MAIN);
    put(0x300, &[1, 0, 0, 0x40]);
    put(0x340, &SUB);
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
