//! Native SDK throughput with synthetic cartridges or Lab's private workload.
use native_retroflux_genesis::Core;
use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::{self, Limits},
};

fn eight_bit(region: u8) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0x7fff] = region << 4 | 12;
    let program = [
        0x3e, 0x40, 0xd3, 0xbf, 0x3e, 0x81, 0xd3, 0xbf, // enable display
        0x3e, 0x90, 0xd3, 0x7f, // PSG channel 0
        0xdb, 0xdc, 0x32, 0, 0xc0, 0x18, 0xf9, // poll controller into RAM
    ];
    rom[..program.len()].copy_from_slice(&program);
    rom
}

fn genesis() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    let program = [
        0x33, 0xfc, 0x81, 0x44, 0, 0xc0, 0, 4, // enable Mode 5 display
        0x33, 0xfc, 0x8c, 0x81, 0, 0xc0, 0, 4, // H40
        0x52, 0x79, 0, 0xff, 0, 0, 0x60, 0xf8, // increment work RAM
    ];
    rom[0x200..0x200 + program.len()].copy_from_slice(&program);
    rom
}

fn replay() -> Result<(), CoreError> {
    let limits = Limits {
        max_json: 256 * 1024,
        max_file: 64 << 20,
        max_content: 4 << 20,
        max_frames: 500_000,
    };
    let routes = workload::read(std::io::stdin().lock(), env!("CARGO_PKG_NAME"), limits)?;
    for route in routes {
        if !matches!(route.mode.as_str(), "sms" | "gg" | "genesis") {
            return Err("unexpected workload mode".into());
        }
        let (image, frames) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        bench::run::<Core>(&name, Content::Bytes(&image), Inputs::Replay(&frames))?.print()?;
    }
    Ok(())
}

#[test]
fn probes_run_guest_code_on_the_expected_machine() {
    use retroflux_test_host::TestHost;
    for (rom, width) in [(eight_bit(4), 256), (eight_bit(6), 160), (genesis(), 320)] {
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        host.run_frames(3).unwrap();
        assert_eq!(host.video.last_frame().unwrap().width, width);
        assert_ne!(&host.session().system_ram()[..2], &[0, 0]);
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
    bench::run::<Core>("bar", Content::None, inputs)?.print()?;
    for (name, rom) in [
        ("sms", eight_bit(4)),
        ("gg", eight_bit(6)),
        ("genesis", genesis()),
    ] {
        bench::run::<Core>(name, Content::Bytes(&rom), inputs)?.print()?;
    }
    Ok(())
}
