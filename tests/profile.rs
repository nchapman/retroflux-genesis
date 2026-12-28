#![cfg(feature = "profile")]

mod support;

use native_retroflux_genesis::{Core, profile};
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;
use std::collections::BTreeMap;

fn step(host: &mut TestHost<Core>) -> BTreeMap<&'static str, u64> {
    host.run_frames(1).unwrap();
    profile::take().into_iter().collect()
}

#[test]
fn halt_cycles_are_not_dispatches_and_mapping_counts_only_visible_pixels() {
    for (region, pixels) in [(0x4c, 256 * 192), (0x6c, 160 * 144)] {
        let mut rom = vec![0; 0x8000];
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        rom[0x7fff] = region;
        // LD A,90; OUT (7f),A; HALT
        rom[..5].copy_from_slice(&[0x3e, 0x90, 0xd3, 0x7f, 0x76]);
        let mut host = support::host::<Core>(Content::Bytes(&rom)).unwrap();
        profile::reset();
        let first = step(&mut host);
        assert_eq!(first["z80.dispatch"], 3);
        assert_eq!(first["psg.writes"], 1);
        let second = step(&mut host);
        assert_eq!(second["z80.dispatch"], 0);
        assert_eq!(second["psg.writes"], 0);
        assert!(second["z80.halt"] > 0);
        assert_eq!(second["video.mapped_pixels"], pixels);
        assert!(!second.contains_key("m68k.dispatch"));
        assert!(!second.contains_key("fm.samples"));
    }
}

#[test]
fn genesis_measures_cpu_bus_raster_and_sound_work_across_a_restore() {
    let mut rom = vec![0; 0x8000];
    rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    // Enable Mode 5 display, then loop on BRA.S.
    rom[0x200..0x20a].copy_from_slice(&[0x33, 0xfc, 0x81, 0x44, 0, 0xc0, 0, 4, 0x60, 0xfe]);
    let mut host = support::host::<Core>(Content::Bytes(&rom)).unwrap();
    profile::reset();
    let cold = host.capture_state().unwrap();
    let first = step(&mut host);
    host.restore_state(&cold).unwrap();
    assert_eq!(
        first,
        step(&mut host),
        "reset vector reads leaked into frame 1"
    );
    assert_eq!(first["dist.bus.access.write16"], 1);
    let state = host.capture_state().unwrap();
    let next = step(&mut host);
    assert_eq!(next["dist.bus.access.write16"], 0);
    // Each taken branch misses the sequential prefetch, then refills it.
    assert_eq!(2 * next["m68k.dispatch"], next["dist.bus.access.read16"]);
    assert!(next["m68k.dispatch"] > 0);
    assert!(next["video.tile_rows"] > 0);
    assert!(next["fm.samples"] > 0);
    assert_eq!(next["dist.video.rows.active"], 224);
    host.restore_state(&state).unwrap();
    assert_eq!(step(&mut host), next);

    // Undrained work from a different family must not appear in the next map.
    host.run_frames(1).unwrap();
    let mut sms = vec![0; 0x8000];
    sms[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    sms[0x7fff] = 0x4c;
    let mut eight = support::host::<Core>(Content::Bytes(&sms)).unwrap();
    assert!(!step(&mut eight).contains_key("m68k.dispatch"));
}
