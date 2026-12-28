//! Native SDK throughput with synthetic cartridges or Lab's private workload.
#[path = "profile/workload.rs"]
mod workload;

use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::Limits,
};

fn eight_bit_rom(region: u8, program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0x7fff] = region << 4 | 12;
    rom[..program.len()].copy_from_slice(program);
    rom
}

fn eight_bit(region: u8) -> Vec<u8> {
    let program = [
        0x3e, 0x40, 0xd3, 0xbf, 0x3e, 0x81, 0xd3, 0xbf, // enable display
        0x3e, 0x90, 0xd3, 0x7f, // PSG channel 0
        0xdb, 0xdc, 0x32, 0, 0xc0, 0x18, 0xf9, // poll controller into RAM
    ];
    eight_bit_rom(region, &program)
}

fn z80_prefix() -> Vec<u8> {
    let program = [
        0xdd, 0x21, 0, 0xc0, // LD IX,$c000
        0xfd, 0x21, 3, 0xc0, // LD IY,$c003
        0x01, 0, 0,    // LD BC,0
        0x79, // loop: LD A,C
        0xdd, 0x86, 1, // ADD A,(IX+1)
        0xfd, 0x77, 0xff, // LD (IY-1),A
        0xfd, 0xcb, 0xff, 0x06, // RLC (IY-1)
        0xed, 0x44, // NEG
        0xdd, 0x77, 1, // LD (IX+1),A
        0xdd, 0xcb, 1, 0x0e, // RRC (IX+1)
        0x03, // INC BC
        0xed, 0x43, 4, 0xc0, // LD ($c004),BC
        0x18, 0xe5, // JR loop
    ];
    eight_bit_rom(4, &program)
}

fn genesis_rom(program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[0x200..0x200 + program.len()].copy_from_slice(program);
    rom
}

fn genesis() -> Vec<u8> {
    let program = [
        0x33, 0xfc, 0x81, 0x44, 0, 0xc0, 0, 4, // enable Mode 5 display
        0x33, 0xfc, 0x8c, 0x81, 0, 0xc0, 0, 4, // H40
        0x52, 0x79, 0, 0xff, 0, 0, 0x60, 0xf8, // increment work RAM
    ];
    genesis_rom(&program)
}

fn m68k_ea() -> Vec<u8> {
    // Fill 16 words forwards while mixing them into a second table backwards.
    let program = [
        0x41, 0xf9, 0, 0xff, 0, 0, // LEA $ff0000,A0
        0x70, 0, // MOVEQ #0,D0
        0x74, 0, // MOVEQ #0,D2
        0x22, 0x48, // pass: MOVEA.L A0,A1
        0x72, 30, // MOVEQ #30,D1
        0x52, 0x80, // loop: ADDQ.L #1,D0
        0x32, 0xc0, // MOVE.W D0,(A1)+
        0xd4, 0x70, 0x10, 0, // ADD.W (A0,D1.W),D2
        0xb5, 0x70, 0x10, 32, // EOR.W D2,32(A0,D1.W)
        0x55, 0x41, // SUBQ.W #2,D1
        0x6a, 0xf0, // BPL loop
        0x21, 0x40, 0, 64, // MOVE.L D0,64(A0)
        0x60, 0xe6, // BRA pass
    ];
    genesis_rom(&program)
}

fn replay() -> Result<(), CoreError> {
    let limits = Limits {
        max_json: 256 * 1024,
        max_file: 64 << 20,
        max_content: 4 << 20,
        max_frames: 500_000,
    };
    let routes = workload::read(std::io::stdin().lock(), limits)?;
    for route in routes {
        if !matches!(route.mode.as_str(), "sms" | "gg" | "genesis") {
            return Err("unexpected workload mode".into());
        }
        let (image, frames) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        let content = Content::Bytes(&image);
        let inputs = Inputs::Replay(&frames);
        if route.candidate_options.is_empty() {
            bench::run::<workload::Filtered>(&name, content, inputs)?
        } else {
            bench::run::<workload::Unfiltered>(&name, content, inputs)?
        }
        .print()?;
    }
    Ok(())
}

#[test]
fn probes_run_guest_code_on_the_expected_machine() {
    use retroflux_test_host::TestHost;
    for (rom, width) in [(eight_bit(4), 256), (eight_bit(6), 160), (genesis(), 320)] {
        let mut host = TestHost::<workload::Filtered>::load(Content::Bytes(&rom)).unwrap();
        host.run_frames(3).unwrap();
        assert_eq!(host.video.last_frame().unwrap().width, width);
        assert_ne!(&host.session().system_ram()[..2], &[0, 0]);
    }
}

#[test]
fn cpu_probes_keep_processing_ram() {
    use retroflux_test_host::TestHost;
    let mut sms = TestHost::<workload::Filtered>::load(Content::Bytes(&z80_prefix())).unwrap();
    let mut md = TestHost::<workload::Filtered>::load(Content::Bytes(&m68k_ea())).unwrap();
    let mut iterations = 0;
    let mut pair = [0; 2];
    let mut table = [0; 32];
    let mut words = 0;
    for _ in 0..3 {
        sms.run_frames(1).unwrap();
        let ram = sms.session().system_ram();
        let count = u16::from_le_bytes([ram[4], ram[5]]);
        assert!(count > iterations);
        iterations = count;
        assert_ne!(ram[1..3], pair);
        pair.copy_from_slice(&ram[1..3]);

        md.run_frames(1).unwrap();
        let ram = md.session().system_ram();
        let count = u32::from_be_bytes(ram[64..68].try_into().unwrap());
        assert!(count > words);
        assert_eq!(count % 16, 0);
        assert_ne!(ram[32..64], table);
        table.copy_from_slice(&ram[32..64]);
        words = count;
    }
}

fn main() -> Result<(), CoreError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args == ["--workload"] {
        return replay();
    }
    if !args.is_empty() {
        return Err("usage: bench [--workload]".into());
    }
    let inputs = Inputs::Synthetic {
        warmup: 30,
        frames: 600,
    };
    bench::run::<workload::Filtered>("bar", Content::None, inputs)?.print()?;
    for (name, rom) in [
        ("sms", eight_bit(4)),
        ("gg", eight_bit(6)),
        ("genesis", genesis()),
        ("z80-prefix", z80_prefix()),
        ("m68k-ea", m68k_ea()),
    ] {
        let content = Content::Bytes(&rom);
        // Preserve the original Genesis snapshot and audio digests.
        if matches!(name, "genesis" | "m68k-ea") {
            bench::run::<workload::Unfiltered>(name, content, inputs)?
        } else {
            bench::run::<workload::Filtered>(name, content, inputs)?
        }
        .print()?;
    }
    Ok(())
}
