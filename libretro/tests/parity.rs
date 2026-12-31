//! Link the actual export into this test binary: no stale cdylib or ROM files.
#[path = "../src/lib.rs"]
mod export;
#[path = "../../tests/support/mod.rs"]
mod files;
mod support;

use files::{host, host_with};
use native_core::Core;
use retroflux_libretro_export::sys;
use retroflux_sdk::{Content, Step};
use retroflux_test_host::TestHost;

type Native = TestHost<Core>;

fn eight_bit(header: u8) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0x7fff] = header;
    let code = [
        0x3e, header, 0x32, 0x01, 0xc0, // LD A,header; LD ($c001),A
        0x3e, 0x80, 0xd3, 0x7f, // PSG tone 0, low nibble
        0x3e, 0x10, 0xd3, 0x7f, // period 256
        0x3e, 0x90, 0xd3, 0x7f, // maximum volume
        0x18, 0xfe, // JR to self
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom
}

fn battery_cart(header: u8) -> Vec<u8> {
    let mut rom = eight_bit(header);
    rom.resize(65536, 0);
    let program = [
        0x3e, 8, 0x32, 0xfc, 0xff, // Map SRAM at $8000.
        0x3e, 0x5a, 0x32, 0, 0x80, // Write the guest marker.
        0x3a, 3, 0x80, 0x32, 4, 0xc0, // Copy host marker into work RAM.
        0x18, 0xfe,
    ];
    rom[..program.len()].copy_from_slice(&program);
    rom
}

fn genesis() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[..4].copy_from_slice(&0x00ff_ff00u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    // Four odd-lane SRAM cells at $200001..$200007.
    rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\0\x07");
    rom[0x200..0x22c].copy_from_slice(&[
        0x13, 0xfc, 0, 0x5a, 0, 0x20, 0, 1, // MOVE.B #$5a,$200001
        0x13, 0xf9, 0, 0x20, 0, 7, 0, 0xff, 0, 4, // MOVE.B $200007,$ff0004
        0x13, 0xfc, 0, 0x85, 0, 0xc0, 0, 0x11, // PSG tone low nibble
        0x13, 0xfc, 0, 0x08, 0, 0xc0, 0, 0x11, // period high bits
        0x13, 0xfc, 0, 0x90, 0, 0xc0, 0, 0x11, // maximum volume
        0x60, 0xfe, // BRA.S to self
    ]);
    rom
}

fn genesis_split() -> Vec<u8> {
    let mut rom = genesis();
    rom.resize(0x80000, 0);
    // Run the same SRAM guest from the packed upper half, selected by VA20.
    rom[4..8].copy_from_slice(&0x100200u32.to_be_bytes());
    rom[0x1a4..0x1a8].copy_from_slice(&0x13ffffu32.to_be_bytes());
    rom.copy_within(0x200..0x8000, 0x40200);
    rom[0x200..0x8000].fill(0);
    rom[0x200..0x202].copy_from_slice(&0x60feu16.to_be_bytes()); // lower mirror loops
    let checksum = rom[0x200..]
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0u16, |sum, &pair| {
            sum.wrapping_add(u16::from_be_bytes(pair))
        });
    rom[0x18e..0x190].copy_from_slice(&checksum.to_be_bytes());
    rom
}

fn genesis_ea() -> Vec<u8> {
    let mut rom = genesis();
    rom.resize(0x300000, 0xff);
    rom[0x182..0x18e].copy_from_slice(b" T-172116-00");
    rom[0x1ba..0x1bc].fill(0xff);
    // Execute the SRAM guest from the upper ROM, using different bank
    // mirrors for its store and load. The packed dump omits the RAM hole.
    rom[4..8].copy_from_slice(&0x300000u32.to_be_bytes());
    rom.copy_within(0x200..0x22c, 0x200000);
    rom[0x200005] = 0x21;
    rom[0x20000b] = 0x2f;
    rom
}

#[derive(Clone, Copy, PartialEq)]
enum Wires {
    Sega,
    Ea,
    Acclaim16,
    Acclaim32,
    Codemasters,
}

// A guest that writes cell zero and reads cell three. `device` is the number
// of address bytes after a device byte; without it, the command carries the cell.
fn genesis_serial(wires: Wires, device: Option<usize>) -> Vec<u8> {
    let drive = |code: &mut Vec<u8>, pins: u8| {
        let mut store = |addr: u8, value: u8| {
            let bank = if wires == Wires::Codemasters {
                0x30
            } else {
                0x20
            };
            code.extend([0x13, 0xfc, 0, value, 0, bank, 0, addr]); // MOVE.B #value,$bb00xx
        };
        match wires {
            Wires::Sega | Wires::Acclaim16 | Wires::Codemasters => store(1, pins),
            Wires::Ea => store(1, (pins & 1) << 7 | (pins & 2) << 5),
            Wires::Acclaim32 => {
                store(0, pins >> 1); // clock before data, so SDA is stable
                store(1, pins & 1);
            }
        }
    };
    let send = |code: &mut Vec<u8>, byte: u8| {
        for shift in (0..8).rev() {
            let bit = (byte >> shift) & 1;
            drive(code, bit);
            drive(code, bit | 2);
        }
        drive(code, 1);
        drive(code, 3); // release SDA for ACK
    };
    let address = |code: &mut Vec<u8>, bytes: usize, cell: u8| {
        send(code, 0xa0);
        for i in 1..=bytes {
            send(code, if i == bytes { cell } else { 0 });
        }
    };
    let mut rom = genesis();
    rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\0\x20\0\x01\0\x20\0\x01");
    let mut code = vec![];
    if wires == Wires::Acclaim32 {
        code.extend([0x33, 0xfc, 0, 0, 0, 0x20, 0, 0]); // MOVE.W #0,$200000 selects the port
    }
    drive(&mut code, 2); // START
    match device {
        None => send(&mut code, 0), // write cell zero
        Some(bytes) => address(&mut code, bytes, 0),
    }
    send(&mut code, 0x5a);
    drive(&mut code, 2); // repeated START
    match device {
        None => send(&mut code, 7), // read host marker at cell three
        Some(bytes) => {
            address(&mut code, bytes, 3);
            drive(&mut code, 2);
            send(&mut code, 0xa1);
        }
    }
    code.extend([0x70, 0]); // MOVEQ #0,D0
    for _ in 0..8 {
        drive(&mut code, 1);
        drive(&mut code, 3);
        let bank = if wires == Wires::Codemasters {
            0x38
        } else {
            0x20
        };
        code.extend([0xd0, 0, 0x12, 0x39, 0, bank, 0, 1]); // ADD.B D0,D0; MOVE.B $bb0001,D1
        match wires {
            Wires::Sega | Wires::Acclaim32 => {}
            Wires::Acclaim16 => code.extend([0xe2, 0x09]), // LSR.B #1,D1
            Wires::Ea | Wires::Codemasters => code.extend([0xee, 0x09]), // LSR.B #7,D1
        }
        code.extend([0x02, 0x01, 0, 1, 0x80, 0x01]); // ANDI.B #1,D1; OR.B D1,D0
    }
    for pins in [1, 3, 0, 2, 3] {
        // NACK, STOP
        drive(&mut code, pins);
    }
    code.extend([0x13, 0xc0, 0, 0xff, 0, 4, 0x60, 0xfe]); // MOVE.B D0,$ff0004; BRA.S *
    rom[0x200..0x200 + code.len()].copy_from_slice(&code);
    rom
}

// Identify the board by product code alone.
fn catalog(mut rom: Vec<u8>, product: &[u8; 12]) -> Vec<u8> {
    rom[0x182..0x18e].copy_from_slice(product);
    rom[0x1b0..0x1bc].fill(0);
    rom
}

fn check_boundary(native: &mut Native) -> Vec<u8> {
    support::check_av(native.session().av_info());
    support::check_memory(sys::RETRO_MEMORY_SYSTEM_RAM, native.session().system_ram());
    support::check_memory(sys::RETRO_MEMORY_VIDEO_RAM, native.session().video_ram());
    support::check_memory(sys::RETRO_MEMORY_SAVE_RAM, &native.save_ram().unwrap());
    let bytes = support::capture(native.session().state_bytes());
    assert!(
        native.capture_state().unwrap() == bytes,
        "state differs across ABI"
    );
    bytes
}

fn step(native: &mut Native) -> Vec<u8> {
    let start = native.audio.samples().len();
    let presentations = native.video.presentations();
    assert_eq!(native.run_frames(1).unwrap(), Step::Continue);
    assert_eq!(native.video.presentations(), presentations + 1);
    let frame = native.video.last_frame().unwrap();
    let audio = &native.audio.samples()[start..];
    assert!(!audio.is_empty());
    support::check_frame((frame.width, frame.height), frame.data, audio);
    check_boundary(native)
}

fn seed(native: &mut Native, save: &[u8]) {
    native.restore_save_ram(save).unwrap();
    support::restore_save(save);
}

// Advance away from the checkpoint on both sides, then exchange snapshots.
// Keep a second, uninterrupted native instance at the original boundary.
fn branch(native: &mut Native, witness: &mut Native) {
    let exported = check_boundary(native);
    let state = native.capture_state().unwrap();
    let save = native.save_ram().unwrap();
    assert!(state == witness.capture_state().unwrap());
    assert_eq!(save, witness.save_ram().unwrap());
    assert!(step(native) != state, "machine did not advance");
    if !save.is_empty() {
        let mut newer = save.clone();
        newer[3] ^= 0x80;
        seed(native, &newer);
    }
    let current = native.save_ram().unwrap();
    native.restore_state(&exported).unwrap();
    assert!(support::restore(&state));
    assert_eq!(native.save_ram().unwrap(), current, "state rewound battery");
    assert!(check_boundary(native) == state);
    if !save.is_empty() {
        seed(native, &save); // Full-context replay also rewinds the host's save.
    }
    for _ in 0..2 {
        let start = native.audio.samples().len();
        let other = witness.audio.samples().len();
        let actual = step(native);
        assert_eq!(witness.run_frames(1).unwrap(), Step::Continue);
        assert_eq!(native.session().av_info(), witness.session().av_info());
        assert!(native.video.last_frame() == witness.video.last_frame());
        assert_eq!(
            &native.audio.samples()[start..],
            &witness.audio.samples()[other..]
        );
        assert_eq!(native.save_ram().unwrap(), witness.save_ram().unwrap());
        assert!(
            actual == witness.capture_state().unwrap(),
            "restore changed continuation"
        );
    }
}

fn exercise(content: Content<'_>, save_len: usize) -> (Vec<u8>, Vec<u8>) {
    let mut native = host::<Core>(content).unwrap();
    let mut witness = host::<Core>(content).unwrap();
    support::load(content);
    let cold = check_boundary(&mut native);
    let initial = native.save_ram().unwrap();
    assert_eq!(initial.len(), save_len);
    branch(&mut native, &mut witness);
    let playing = check_boundary(&mut native);
    let mut invalid = cold.clone();
    if invalid.len() == 1 {
        invalid[0] = 0xff; // fixture column
    } else {
        // Force rejection at the last decoded device, not the outer digest.
        let (body, digest) = invalid.split_at_mut(cold.len() - 32);
        // The default Genesis mix appends a stereo i16 pair after the reset clock.
        let filtered =
            matches!(content, Content::Bytes(rom) if &rom[0x100..0x10c] == b"SEGA GENESIS");
        let end = body.len() - if filtered { 4 } else { 0 };
        body[end - 4..end].fill(0); // invalid reset clock
        digest.copy_from_slice(blake3::hash(body).as_bytes());
    }
    assert!(!support::restore(&invalid));
    assert!(check_boundary(&mut native) == playing);
    branch(&mut native, &mut witness);
    let mut save = native.save_ram().unwrap();
    if !save.is_empty() {
        assert_ne!(initial[0], 0x5a);
        assert_eq!(save[0], 0x5a, "guest write to battery RAM");
        // The program rewrites cell zero on reset. A separate host marker
        // distinguishes persisted data from the boot program running again.
        save[3] = 0x37;
        seed(&mut native, &save);
    } else if let Content::Bytes(rom) = content {
        let tag = rom[0x7fff];
        let frame = native.video.last_frame().unwrap();
        let size = if tag == 0x4c { (256, 192) } else { (160, 144) };
        assert_eq!((frame.width, frame.height), size);
        assert_eq!(native.session().system_ram()[1], tag, "Z80 store at $c001");
    }
    for _ in 0..2 {
        let running = native.capture_state().unwrap();
        native.reset().unwrap();
        support::reset();
        assert_eq!(native.save_ram().unwrap(), save);
        assert!(check_boundary(&mut native) != running, "reset did nothing");
        step(&mut native);
    }
    support::unload();
    (cold, save)
}

#[test]
fn native_and_exported_lifecycles_match_across_system_switches() {
    let sms = eight_bit(0x4c); // Export SMS, 32 KiB
    let gg = eight_bit(0x6c); // Export Game Gear, 32 KiB
    let sms_battery = battery_cart(0x4e);
    let gg_battery = battery_cart(0x6e);
    let md = genesis();
    let mut default_sram = md.clone();
    default_sram.resize(0x200000, 0);
    default_sram[0x1b0..0x1bc].fill(0);
    // Both byte lanes are connected: host cells 0 and 3 are $200000 and $200003.
    default_sram[0x207] = 0;
    default_sram[0x20d] = 3;
    let serial = genesis_serial(Wires::Sega, None);
    let catalog_serial = catalog(serial.clone(), b" 00004076-00");
    let ea_serial = catalog(genesis_serial(Wires::Ea, None), b" T-50396-00 ");
    let acclaim_16m = catalog(genesis_serial(Wires::Acclaim16, Some(1)), b" T-081326-00");
    let acclaim_32m = catalog(genesis_serial(Wires::Acclaim32, Some(1)), b" T-081276-00");
    let acclaim_wide = catalog(genesis_serial(Wires::Acclaim32, Some(2)), b" T-81476-00 ");
    let j_cart = catalog(genesis_serial(Wires::Codemasters, Some(1)), b" T-120096-50");
    let cricket = catalog(genesis_serial(Wires::Codemasters, Some(2)), b" T-120146-50");
    let mut gun = md.clone();
    gun[0x150..0x157].copy_from_slice(b"MENACER");
    let mut svp = md.clone();
    svp[0x1c8..0x1ca].copy_from_slice(b"SV");
    // The DSP counts through its DRAM, so a snapshot always has it mid-loop.
    let dsp: [u16; 9] = [
        0x08e0, 0, 0x08e0, 0x0818, 0x00c0, 0x9801, 0x00c3, 0x4c00, 0x0405,
    ];
    for (i, word) in dsp.into_iter().enumerate() {
        svp[0x800 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
    }
    let catalog_sram = catalog(md.clone(), b" T-50086-00 ");
    let ea = genesis_ea();
    let split = genesis_split();
    support::init();
    let cases = [
        (Content::None, 0),
        (Content::Bytes(&sms), 0),
        (Content::Bytes(&gg), 0),
        (Content::Bytes(&md), 4),
        (Content::Bytes(&default_sram), 65536),
        (Content::Bytes(&serial), 128),
        (Content::Bytes(&catalog_serial), 128),
        (Content::Bytes(&ea_serial), 128),
        (Content::Bytes(&acclaim_16m), 256),
        (Content::Bytes(&acclaim_32m), 256),
        (Content::Bytes(&acclaim_wide), 8192),
        (Content::Bytes(&j_cart), 2048),
        (Content::Bytes(&cricket), 8192),
        (Content::Bytes(&gun), 4),
        (Content::Bytes(&svp), 4),
        (Content::Bytes(&catalog_sram), 8192),
        (Content::Bytes(&ea), 32768),
        (Content::Bytes(&split), 4),
        (Content::Bytes(&sms_battery), 32768),
        (Content::Bytes(&gg_battery), 32768),
    ];
    let baselines = cases.map(|(content, save_len)| exercise(content, save_len));
    for ((content, _), (cold, save)) in cases.into_iter().zip(baselines) {
        let mut native = host::<Core>(content).unwrap();
        support::load(content);
        assert!(
            check_boundary(&mut native) == cold,
            "cold state leaked across loads"
        );
        if !save.is_empty() {
            assert_ne!(native.save_ram().unwrap(), save);
            seed(&mut native, &save);
            check_boundary(&mut native);
            assert_eq!(native.save_ram().unwrap(), save);
        } else {
            assert!(native.save_ram().unwrap().is_empty());
        }
        step(&mut native);
        assert_eq!(native.save_ram().unwrap(), save);
        if !save.is_empty() {
            assert_eq!(native.session().system_ram()[4], 0x37, "guest cold read");
        }
        support::unload();
    }

    // The first Master System and the Game Gear share a state size; length
    // alone cannot guard them.
    let first = [("retroflux_genesis_system", "sms")];
    let mut source = host_with::<Core>(Content::Bytes(&sms), &first).unwrap();
    let foreign = source.capture_state().unwrap();
    let mut target = host::<Core>(Content::Bytes(&gg)).unwrap();
    support::load(Content::Bytes(&gg));
    assert_eq!(target.session().state_bytes(), foreign.len());
    assert!(target.restore_state(&foreign).is_err());
    assert!(!support::restore(&foreign));
    step(&mut target);
    support::unload();
    filter_overrides(Content::Bytes(&md));
    mixed_pads();
    support::deinit();
    support::discs::exercise();
}

fn filter_overrides(content: Content<'_>) {
    let mut default = host::<Core>(content).unwrap();
    default.run_frames(1).unwrap();
    for (setting, value) in [(c"disabled", "disabled"), (c"low-pass", "low-pass")] {
        support::filter(Some(setting));
        support::load(content);
        let mut native =
            host_with::<Core>(content, &[("retroflux_genesis_audio_filter", value)]).unwrap();
        step(&mut native);
        assert_eq!(
            native.audio.samples() == default.audio.samples(),
            value == "low-pass"
        );
        support::unload();
    }
    support::filter(None);
}

// Read the third TH low from both ports every scan: 00DU on a three-button
// pad versus 0000 on a six-button pad. Start with a six-button header.
fn pad_probe() -> Vec<u8> {
    let mut rom = genesis();
    rom[0x190] = b'6';
    let mut code = Vec::new();
    for port in [3, 5] {
        code.extend([0x13fc, 64, 0xa1, port, 0x13fc, 64, 0xa1, port + 6]);
    }
    let scan = code.len();
    for port in [3, 5] {
        for _ in 0..2 {
            code.extend([0x13fc, 0, 0xa1, port, 0x13fc, 64, 0xa1, port]);
        }
        code.extend([0x13fc, 0, 0xa1, port]);
        code.extend([0x13f9, 0xa1, port, 0xff, (port - 3) / 2]);
        code.extend([0x13fc, 64, 0xa1, port]);
    }
    code.extend(std::iter::repeat_n(0x4e71, 3500)); // wait for timeout
    code.push(0x6000);
    code.push((-2 * (code.len() - scan) as i16) as u16);
    for (dst, word) in rom[0x200..].as_chunks_mut::<2>().0.iter_mut().zip(code) {
        dst.copy_from_slice(&word.to_be_bytes());
    }
    rom
}

fn mixed_pads() {
    let rom = pad_probe();
    let content = Content::Bytes(&rom);
    let mut native = host::<Core>(content).unwrap();
    support::load(content);
    let select = |native: &mut Native, port, choice| {
        native
            .session_mut()
            .set_joypad_subclass(port, choice)
            .unwrap();
        support::controller(
            port,
            match choice {
                None => 1,
                Some(0) => 257,
                Some(1) => 513,
                _ => unreachable!(),
            },
        );
    };
    let read = |native: &mut Native, expected: [u8; 2]| {
        let state = step(native);
        assert_eq!(&native.session().system_ram()[..2], &expected);
        state
    };
    read(&mut native, [0x30, 0x30]);
    select(&mut native, 1, Some(0));
    let mixed = read(&mut native, [0x30, 0x33]);
    native.reset().unwrap();
    support::reset();
    read(&mut native, [0x30, 0x33]);
    select(&mut native, 0, Some(0));
    read(&mut native, [0x33, 0x33]);
    select(&mut native, 1, Some(1));
    let opposite = read(&mut native, [0x33, 0x30]);
    assert!(!support::restore(&mixed));
    assert!(native.restore_state(&mixed).is_err());
    assert!(check_boundary(&mut native) == opposite);
    read(&mut native, [0x33, 0x30]);
    select(&mut native, 0, Some(1));
    select(&mut native, 1, Some(0));
    assert!(support::restore(&mixed));
    native.restore_state(&mixed).unwrap();
    assert!(check_boundary(&mut native) == mixed);
    read(&mut native, [0x30, 0x33]);
    support::unload();

    // The export remembers host selections, not the previous guest's TH phase.
    support::load(content);
    let mut native = host::<Core>(content).unwrap();
    native
        .session_mut()
        .set_joypad_subclass(1, Some(0))
        .unwrap();
    read(&mut native, [0x30, 0x33]);
    select(&mut native, 0, None);
    select(&mut native, 1, None);
    read(&mut native, [0x30, 0x30]);
    support::unload();
}
